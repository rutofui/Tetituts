import { element, liveStatus } from "../lib/dom.js";
import { isSinglePress } from "../lib/keyboard.js";
import { captureFailed, controlReason, macInputNeeds, crossing, edgeSpan, hasDisplay, missingControlPermission, needsWaylandEdge,
  sharedCrossingReason, SHARED_START, showControl, waylandCaptureReason, waylandEdgeHint } from "../lib/control.js";
import { displayIndex } from "../lib/displays.js";
import { fitView, globalRects, toView } from "../lib/geometry.js";
import { navigateGroup } from "../lib/navigation.js";
import { pairingRequests, pairingRetryHint, pairingWindow } from "../lib/pairing.js";
import { sessionOs } from "../lib/support.js";
import { sessionReceiverLabel, sessionView, sharedPointerEnabled } from "../lib/session.js";
import { clipboardScope } from "../lib/sharing.js";

const idOf = (s, id) => id === "self" ? s.me.id : id;
const set = (node, text) => { if (node.textContent !== text) node.textContent = text; };
const routes = { lan: "LAN", tailscale: "Tailscale", ble: "Bluetooth" };
const connectionLabels = { pairing: "Pairing…", online: "Connected", connecting: "Connecting…", offline: "Offline" };

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const make = element.bind(null, doc);
  function button(action, label, fn) {
    const b = make("button", { type: "button", "data-action": action }, label);
    b.addEventListener("click", fn);
    return b;
  }
  const row = (title, hint, action, key) => {
    const wrap = make("div", { class: "home-row", "data-row": key });
    const text = make("div");
    text.append(make("strong", {}, title), hint);
    wrap.append(text, action);
    return wrap;
  };
  const first = make("div", { class: "home-welcome" });
  const add = () => ctx.show("devices", { add: true });
  const requests = pairingRequests(ctx, root, { onWindowChange: updatePairing });
  const title = make("h2");
  const guide = make("p", { ...liveStatus, id: "home-pair-guide" });
  const countdown = make("span", { class: "home-countdown", role: "timer" });
  const actions = make("div", { class: "home-pair-actions" });
  const addFirst = button("add-first", "Find nearby computers", add);
  let pairingNotice, pairingTimer;
  const changePairing = open => () => {
    const b = first.hidden ? pairing : open ? allow : stop;
    if (root.hidden || (open && first.hidden) || b.hidden || b.disabled || b.hasAttribute("aria-disabled")) return;
    ctx.dismiss_notice?.(pairingNotice);
    requests.setWindow(open).catch(e => {
      pairingNotice = ctx.notify(e?.message || "Could not change the pairing window.");
    });
  };
  const retry = requests.retryButton();
  const recovery = make("p", { ...liveStatus, class: "home-hint", id: "home-pair-recovery" });
  const allow = button("pairing-open", "Allow pairing for 60 seconds", changePairing(true));
  const stop = button("pairing-close", "Close pairing", changePairing(false));
  for (const b of [allow, stop]) {
    b.setAttribute("aria-describedby", "home-pair-guide");
  }
  actions.append(addFirst, allow, stop, retry);
  const settings = button("pairing-settings", "Open Settings", () => ctx.show("settings", { listening: true }));
  const moreConnections = make("details");
  moreConnections.append(make("summary", {}, "More connection options"),
    button("manual-first", "Connect by address", () => ctx.show("connect", { manual: true })),
    button("network-first", "Network & Tailscale", () => ctx.show("connect")));
  first.append(make("span", { class: "home-illustration", "aria-hidden": "true" }),
    title, guide, countdown, actions, settings, moreConnections);
  const pairing = button("pairing-active", "Pairing is open · Review or close", () => {
    if (s?.pairing?.awaiting_decision) changePairing(false)();
    else add();
  });
  function updatePairing() {
    const remaining = (s?.pairing?.open_until ?? 0) - Date.now();
    const { open, receiving, reviewing, canStop, missing, canRetry, message } = pairingWindow(ctx, s?.pairing);
    recovery.hidden = !first.hidden || !missing;
    if (!recovery.hidden) set(recovery, message);
    // Keep a single retry in the tab order, including after the first pair.
    if (canRetry && first.hidden === actions.contains(retry)) {
      retry.remove();
      if (first.hidden) root.insertBefore(retry, pairing);
      else actions.append(retry);
    }
    retry.hidden = !canRetry;
    retry.setAttribute("aria-describedby", first.hidden ? "home-pair-recovery" : "home-pair-guide");
    pairing.hidden = !canStop || !first.hidden;
    set(pairing, reviewing ? "Close pairing" : "Pairing is open · Review or close");
    if (pairingTimer && (first.hidden || reviewing || !open)) {
      clearInterval(pairingTimer);
      pairingTimer = null;
    }
    if (first.hidden) return;
    const focused = doc.activeElement;
    const listening = s.me.listening !== false && s.settings?.listening !== false;
    set(title, reviewing ? "Pairing in progress" : open ? "Ready to pair" : "Pair your computers");
    set(guide, reviewing ? message : open
      ? `On the other computer, choose Find nearby computers or open Devices. Select Add device if shown, then Pair next to ${s.me.name || "this computer"}.`
      : !listening ? "To receive a pairing request, check “Accept incoming connections” in Settings."
      : pairingRetryHint(s.pairing) || "Connect both computers to the same network. Allow pairing on one, then find it from the other.");
    countdown.hidden = reviewing || !open;
    stop.hidden = !canStop;
    addFirst.hidden = allow.hidden = moreConnections.hidden = reviewing || open;
    allow.disabled = !listening;
    settings.hidden = reviewing || open || listening;
    if (open && !reviewing) {
      set(countdown, `${Math.ceil(remaining / 1000)} s left`);
      if (!pairingTimer) pairingTimer = setInterval(() => {
        const seconds = Math.ceil((s.pairing.open_until - Date.now()) / 1000);
        if (seconds > 0) set(countdown, `${seconds} s left`);
        else updatePairing();
      }, 1000);
    }
    requests.syncWindow(receiving);
    if (!reviewing && !root.hidden && first.contains(focused) && (focused.disabled || focused.closest("[hidden]"))) {
      (open ? stop : listening ? allow : settings).focus?.();
    }
  }
  const work = make("div", { class: "home-work" });
  const desk = make("div", { class: "home-desk" });
  const art = make("div", { class: "home-art", "aria-hidden": "true" });
  const names = make("div", { class: "home-names", role: "group", "aria-label": "Select a computer for details" });
  const placement = button("place-displays", "", () => {
    const missing = monitors.find(({ id, rect }) => displays.missing(id, rect.id));
    ctx.show("layout", missing ? { device: missing.id } : {});
  });
  const note = make("p", { class: "home-hint" }, "Select a computer to see controls and permissions.");
  desk.append(art, names, note, placement);

  let s, displays, picked, signature, stopDeviceKeys, monitors = [], stations = [];
  const inspect = make("div", { class: "home-inspect", id: "home-details", role: "region", "aria-labelledby": "home-details-name" });
  const info = make("div"), name = make("strong", { id: "home-details-name" }), detail = make("p");
  info.append(name, detail);
  const take = button("control-peer", "", () => { if (!take.hidden && !ctx.pendingControl?.()) ctx.controlPeer(picked); });
  const repair = button("fix-control", "", () => {
    if (!picked || repair.hidden) return;
    const route = repair.getAttribute("data-route");
    if (route === "onboarding") ctx.show("onboarding", { inputRoles: { source: true, target: sharedPointerEnabled(s, ctx.os) } });
    else if (route === "permissions") ctx.show("devices", { device: picked, permission: "control" });
    else if (route === "layout") ctx.show("layout", { device: picked });
    else ctx.show("settings", { [route]: true });
  });
  const more = button("device-details", "Device details", () =>
    picked === s.me.id ? ctx.show("settings") :
      ctx.show(s.peers.some(p => p.id === picked) ? "devices" : "layout", { device: picked }));
  function closeDetails() {
    const prev = stations.find(x => x.id === picked);
    select(null);
    prev?.key.focus?.();
  }
  const close = button("close-details", "×", closeDetails);
  close.setAttribute("aria-label", "Close device details");
  close.setAttribute("aria-keyshortcuts", "Escape");
  close.setAttribute("data-tooltip", "Close device details (Esc)");
  inspect.append(info, take, repair, more, close);
  work.addEventListener("keydown", e => {
    // Leave the configured return shortcut and any open dialogs alone.
    if (!isSinglePress(e, "Escape") || !picked || root.hidden || work.hidden ||
        e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
    if (!desk.contains(e.target) && !inspect.contains(e.target)) return;
    e.preventDefault();
    closeDetails();
  });
  const share = make("div", { class: "home-sharing" });
  const heading = make("div", { class: "home-sharing-title" });
  const manage = button("manage-sharing", "Manage", () => ctx.show("transfer"));
  heading.append(make("h2", {}, "Sharing"), manage);
  const clipDetails = make("div", { class: "home-clip-details" });
  const clipHint = make("p", { id: "home-clip-scope", "data-home-clipboard": "", "aria-live": "polite" });
  const review = button("review-clipboard", "Review permissions", () => ctx.show("transfer", { clipboard: true }));
  clipDetails.append(clipHint, review);
  const clipControl = make("div", { class: "home-clip-control" });
  const clipState = make("span", { "data-clip-switch-state": "", "aria-hidden": "true" });
  const clip = button("toggle-clipboard", "", event => {
    if (event.detail > 1 || clip.disabled || ctx.clipboardPending?.()) return;
    ctx.toggleClipboard();
  });
  const checkClip = button("clipboard-check", "Check status", () => ctx.checkClipboard?.());
  checkClip.setAttribute("aria-label", "Check status of clipboard sharing");
  checkClip.setAttribute("aria-describedby", "home-clip-scope");
  checkClip.hidden = true;
  clipControl.append(clipState, clip, checkClip);
  function refreshClipboard() {
    const waiting = !s?.session_blocked && ctx.clipboardPending?.();
    const recovery = s?.session_blocked ? null : ctx.clipboardRecovery?.();
    const scope = clipboardScope(s);
    const canReview = !waiting && scope.review;
    const enabled = !!s?.clipboard && !s.session_blocked && !s.clipboard.paused;
    const active = scope.kind === "allowed" || scope.kind === "receive";
    set(clipHint, recovery?.message ?? (waiting ? "Waiting for clipboard status…" : scope.summary));
    set(clipState, waiting || !s?.clipboard ? "" : !enabled ? "Paused" : active ? "On" : "Idle");
    clip.disabled = !s?.clipboard || !!s.session_blocked;
    if (waiting) {
      clip.setAttribute("aria-disabled", "true");
      clip.setAttribute("aria-busy", "true");
    } else {
      clip.removeAttribute("aria-disabled");
      clip.removeAttribute("aria-busy");
    }
    clip.setAttribute("aria-checked", String(enabled));
    const focused = doc.activeElement;
    const move = (focused === review && !canReview) || (focused === clip && recovery) || (focused === checkClip && !recovery);
    clip.hidden = !!recovery;
    checkClip.hidden = !recovery;
    for (const attr of ["aria-disabled", "aria-busy"]) {
      if (recovery?.checking) checkClip.setAttribute(attr, "true");
      else checkClip.removeAttribute(attr);
    }
    if (move) (recovery ? checkClip : clip.disabled ? manage : clip).focus?.();
    review.hidden = !canReview;
  }
  clip.setAttribute("role", "switch");
  clip.setAttribute("aria-label", "Clipboard sync");
  clip.setAttribute("aria-describedby", "home-clip-scope");
  const pending = button("pending-transfers", "", () => ctx.show("transfer", { pending: true }));
  share.append(heading, pending, row("Clipboard sync", clipDetails, clipControl, "clipboard"),
    row("Send files", make("p", {}, "Review the file and recipient before sending."), button("choose-files", "Choose files…", () => ctx.chooseFiles()), "files"));
  work.append(desk, inspect, share);
  first.hidden = work.hidden = pairing.hidden = recovery.hidden = true;
  root.replaceChildren(recovery, pairing, requests.statusCheck(), first, work);

  function select(id) {
    picked = picked === id ? null : id;
    refresh();
  }
  function size() {
    const w = art.clientWidth, h = art.clientHeight;
    if (!w || !h) return;
    const view = fitView(monitors.map(m => m.rect), { w, h }, Math.min(w * .04, h * .08, 22));
    for (const { rect, screen } of monitors) {
      const r = toView(rect, view);
      // A very small screen would be a misleading hit target. Its computer
      // remains available in the labelled, keyboard-accessible list.
      screen.hidden = r.w < 56 || r.h < 46;
      Object.assign(screen.style, { left: r.x + "px", top: r.y + "px", width: r.w + "px", height: r.h + "px" });
    }
  }
  const observer = typeof ResizeObserver === "function" ? new ResizeObserver(size) : null;
  observer?.observe(art);

  function buildMap(rects, peers) {
    stopDeviceKeys?.();
    const focused = doc.activeElement;
    const prior = stations.find(x => x.key === focused);
    monitors = [];
    const ids = [...new Set([...rects.map(r => idOf(s, r.device)), s.me.id, ...peers.map(p => p.id)])];
    // Keep the preview independent of the selected details and the actual input receiver.
    let hovered, keyboard;
    const groups = new Map();
    function preview() {
      for (const [id, nodes] of groups) {
        for (const node of nodes) {
          if (id === (hovered ?? keyboard)) node.setAttribute("data-preview", "");
          else node.removeAttribute("data-preview");
        }
      }
    }
    stations = ids.map((id, i) => {
      const key = button("select-device", "", () => select(id));
      key.setAttribute("data-select", id);
      if (id !== s.me.id) key.setAttribute("data-file-recipient", id);
      key.setAttribute("aria-controls", "home-details");
      key.addEventListener("focus", () => {
        if (key.matches?.(":focus-visible") === false) return;
        hovered = null;
        keyboard = id;
        preview();
      });
      key.addEventListener("blur", () => { keyboard = null; preview(); });
      const title = make("strong"), status = make("span");
      key.append(title, status);
      const nodes = [key];
      groups.set(id, nodes);
      const screens = rects.filter(r => idOf(s, r.device) === id);
      for (const rect of screens) {
        // The named button below is the accessible and keyboard target for
        // the same selection. Exact positions and route spans stay in logical units.
        const screen = make("span", { class: "home-screen", "data-display": rect.id, "data-station": id });
        if (id !== s.me.id) screen.setAttribute("data-file-recipient", id);
        nodes.push(screen);
        const glass = make("span", { class: "home-glass", "data-tone": i % 3 });
        const n = displays.number(id, rect.id);
        if (n) glass.append(make("b", {}, String(n)));
        screen.append(glass);
        screen.addEventListener("click", () => { select(id); key.focus?.({ preventScroll: true }); });
        const edges = [];
        for (const r of s.layout.routes ?? []) {
          if (idOf(s, r.from[0]) !== id || r.from[1] !== rect.id) continue;
          const span = edgeSpan(rect, r);
          if (!span) continue;
          const edge = make("i", { "data-edge": r.side });
          edge.style[span.vertical ? "top" : "left"] = span.offset * 100 + "%";
          edge.style[span.vertical ? "height" : "width"] = span.fraction * 100 + "%";
          glass.append(edge);
          edges.push({ edge, target: idOf(s, r.to[0]), display: r.to[1] });
        }
        monitors.push({ id, rect, screen, edges });
      }
      const leave = () => {
        if (hovered === id) { hovered = null; preview(); }
      };
      for (const node of nodes) {
        node.addEventListener("pointerenter", e => {
          if (e.pointerType !== "touch") { hovered = id; preview(); }
        });
        node.addEventListener("pointerleave", leave);
        node.addEventListener("pointercancel", leave);
      }
      const labels = screens.map(r => displays.number(id, r.id)).filter(Boolean).join(", ");
      return { id, key, title, status, labels, placed: screens.length > 0 };
    });
    const singleRow = rects.every((r, i) => !i || r.x >= rects[i - 1].x + rects[i - 1].w);
    art.setAttribute("data-horizontal", String(singleRow));
    art.replaceChildren(...monitors.map(m => m.screen));
    art.hidden = !monitors.length;
    names.replaceChildren(...stations.map(x => x.key));
    stopDeviceKeys = navigateGroup(stations.map(({ key }) => ({ button: key })));
    if (prior) (stations.find(x => x.id === prior.id) ?? stations[0])?.key.focus?.({ preventScroll: true });
    size();
  }

  function refresh() {
    if (!s?.me || work.hidden) return;
    const view = sessionView(s, ctx.os);
    const peers = s.peers ?? [];
    const local = s.me.id;
    const connections = new Map(peers.map(p => [p.id, p]));
    const selected = connections.get(picked);
    if (picked && !stations.some(x => x.id === picked)) {
      picked = null;
      if (inspect.contains(doc.activeElement)) stations.find(x => x.id === local)?.key.focus?.();
    }
    const canAsk = showControl(s, selected, ctx.os);
    const reason = controlReason(s, selected, ctx.os);
    const shared = view.kind === "pointer" && sharedPointerEnabled(s, ctx.os);
    const waitingForMotion = view.kind === "unknown" && s.focus?.mode === "local" && sharedPointerEnabled(s, ctx.os);
    const holder = shared ? s.pointer_on : view.kind === "remote" ? s.focus.peer : local;
    const returning = holder !== local && holder === picked;
    const ready = selected?.online && !selected.pending_pair;
    const pathReason = (shared || waitingForMotion) && ready ? sharedCrossingReason(s, selected, ctx.os) : reason;
    const showPath = ready && !pathReason && (canAsk || returning || (shared && holder === local));
    const destination = returning ? local : picked;
    const classify = (node, id, missing = false) => {
      node.setAttribute("data-receiving", String(!missing && view.receivers.has(id)));
      node.setAttribute("data-live", String(!missing && (id === local || !!connections.get(id)?.online)));
    };
    for (const { id, rect, screen, edges } of monitors) {
      const missing = displays.missing(id, rect.id);
      classify(screen, id, missing);
      screen.setAttribute("data-missing", String(missing));
      screen.setAttribute("data-tooltip", `Monitor ${displays.number(id, rect.id)} · ${displays.name(id)}${missing ? " · Not detected" : ""}`);
      screen.setAttribute("data-selected", String(picked === id));
      for (const { edge, target, display } of edges) {
        edge.hidden = !showPath || missing || id !== holder || target !== destination || displays.missing(target, display);
      }
    }
    stations.forEach(({ id, key, title, status, placed, labels }) => {
      const p = connections.get(id), here = id === local;
      const connection = here ? "local" : displays.unknown(id) ? "missing" : p?.pending_pair ? "pairing" : p?.online ? "online" : p?.connecting ? "connecting" : "offline";
      const parts = [];
      if (here) parts.push("This computer");
      if (view.receivers.has(id)) parts.push(sessionReceiverLabel(s, view));
      else if (!here) parts.push(connection === "missing" ? "Not detected" : connectionLabels[connection]);
      const route = connection === "online" && routes[p?.route?.kind];
      if (route) parts.push(route);
      if (!placed) parts.push("Unplaced");
      classify(key, id);
      key.setAttribute("data-connection", connection);
      key.setAttribute("aria-pressed", String(picked === id));
      key.setAttribute("aria-expanded", String(picked === id));
      key.setAttribute("data-local-device", String(here));
      set(title, (labels ? labels + " · " : "") + displays.name(id));
      set(status, parts.join(" · "));
    });
    inspect.hidden = !picked;
    note.hidden = !!picked || !placement.hidden;
    if (!picked) return;
    const label = displays.name(picked);
    set(name, label);
    set(more, picked === local ? "Settings" : selected ? "Device details" : "Arrange displays");
    const checkShared = ready && (waitingForMotion || (shared && (returning || holder === local)));
    const missingEdge = checkShared && !pathReason && !crossing(s, destination, holder);
    const needsPermission = checkShared
      ? sessionOs(s.backends, ctx.os) === "macos" && macInputNeeds(s.os_permissions, { source: true, target: true }).label
      : missingControlPermission(s, ctx.os);
    const needsEdge = canAsk && needsWaylandEdge(s);
    const needsPortal = needsEdge && s.me.controller && !!waylandCaptureReason(s);
    let route = "";
    if (canAsk || checkShared) {
      if (needsPermission) route = "onboarding";
      else if (captureFailed(s)) route = "capture";
      else if (checkShared) {
        if (!selected.my_perms?.control) route = "permissions";
        else if (missingEdge || (!hasDisplay(s, selected) && selected.caps?.includes("shared_pointer"))) route = "layout";
        else if (pathReason && s.capture !== "starting") route = "sharedPointer";
      } else if (!s.me.controller) route = "control";
      else if (needsPortal) route = "wayland";
      else if (!hasDisplay(s, selected) || (needsEdge && !reason && !crossing(s, picked))) route = "layout";
    }
    const focused = doc.activeElement;
    take.hidden = !canAsk || !!reason || needsEdge;
    if (ctx.pendingControl?.()) take.setAttribute("aria-disabled", "true");
    else take.removeAttribute("aria-disabled");
    set(take, `Control ${label}`);
    repair.hidden = !route;
    if ((focused === take || focused === repair) && focused.hidden) stations.find(x => x.id === picked)?.key.focus?.();
    repair.setAttribute("data-route", route);
    set(repair, ({ onboarding: "System permissions", permissions: "Review permissions", layout: "Arrange displays",
      sharedPointer: "Pointer settings", capture: "Input settings" })[route] ?? "Open Settings");
    const hint = picked === local ? "This computer" : !selected ? (displays.unknown(picked)
      ? "This computer is no longer detected. Review its saved displays before removing them."
      : "This computer is part of the saved layout.") : !selected.online ? reason :
      missingEdge ? "No direct crossing between these computers. Check their edges in Arrange displays." :
      waitingForMotion ? pathReason || SHARED_START :
      returning || (shared && holder === local) ? pathReason || crossing(s, destination, holder) || view.message :
      !canAsk ? view.message :
      needsEdge ? reason || waylandEdgeHint(s, picked) :
      reason || (showPath && crossing(s, destination, holder)) || "No direct crossing from this computer. Use the Control button or arrange displays.";
    set(detail, hint);
  }

  return {
    refreshClipboard,
    resize: size,
    update(next) {
      s = next;
      const peers = s?.peers ?? [];
      const hadFocus = work.contains(doc.activeElement);
      first.hidden = !s?.me || !!peers.length;
      work.hidden = !s?.me || !peers.length;
      updatePairing();
      if (work.hidden) {
        if (hadFocus && !first.hidden) (stop.hidden ? addFirst : stop).focus?.();
        stopDeviceKeys?.();
        stopDeviceKeys = null;
        picked = null;
        signature = null;
        monitors = [];
        stations = [];
        art.replaceChildren();
        names.replaceChildren();
        return;
      }
      const layout = s.layout ?? {};
      displays = displayIndex(s);
      const rects = layout.doc?.devices ? globalRects(layout.doc).filter(r => r.w > 0 && r.h > 0) : [];
      rects.sort((a,b) => a.x - b.x || a.y - b.y);
      const nextKey = JSON.stringify([s.me.id, peers.map(p => p.id), rects.map(r => [r, displays.number(r.device, r.id)]), layout.routes]);
      if (signature !== nextKey) { signature = nextKey; buildMap(rects, peers); }
      const unplaced = stations.some(d => !d.placed) || layout.doc?.unplaced_monitors?.length > 0;
      const missing = rects.some(r => displays.missing(r.device, r.id));
      placement.hidden = !unplaced && !missing;
      set(placement, missing ? "Review undetected displays" : unplaced ? "Some displays are unplaced · Arrange displays" : "");
      const count = (s.transfers ?? []).filter(t => t.direction === "receive" && ["offered","conflict"].includes(t.state?.type)).length;
      pending.hidden = !count;
      set(pending, `Review ${count} incoming transfer${count === 1 ? "" : "s"}`);
      refreshClipboard();
      refresh();
    },
    unmount() {
      clearInterval(pairingTimer);
      requests.stop();
      stopDeviceKeys?.();
      observer?.disconnect();
      root.replaceChildren();
    },
  };
}
