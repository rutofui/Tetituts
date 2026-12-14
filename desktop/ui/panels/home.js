import { element, preventRepeatedEnter } from "../lib/dom.js";
import { controlReason, crossing, hasDisplay, needsInputPermission, showControl } from "../lib/control.js";
import { displayIndex } from "../lib/displays.js";
import { fitView, globalRects, toView } from "../lib/geometry.js";
import { navigateGroup } from "../lib/navigation.js";
import { sessionReceiverLabel, sessionView } from "../lib/session.js";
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
  const addFirst = button("add-first", "Add device", add);
  first.append(make("span", { class: "home-illustration", "aria-hidden": "true" }),
    make("h2", {}, "Add your first device"),
    make("p", {}, "Connect a second computer to share a mouse and keyboard, copy text or send files. You choose which access to allow."),
    addFirst,
    button("manual-first", "Connect by address", () => ctx.show("connect", { manual: true })));
  const pairing = button("pairing-active", "Pairing is open · Review or close", add);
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
    if (repair.getAttribute("data-route") === "onboarding") ctx.show("onboarding");
    else if (repair.getAttribute("data-route") === "settings") ctx.show("settings", { control: true });
    else ctx.show("layout", { device: picked });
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
    if (e.key !== "Escape" || !picked || root.hidden || work.hidden || e.defaultPrevented ||
        e.isComposing || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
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
  const clip = button("toggle-clipboard", "", () => {
    if (!clip.disabled && !ctx.clipboardPending?.()) ctx.toggleClipboard();
  });
  clip.addEventListener("keydown", preventRepeatedEnter);
  clipControl.append(clipState, clip);
  function refreshClipboard() {
    const waiting = ctx.clipboardPending?.();
    const scope = clipboardScope(s);
    const blocked = !waiting && scope.kind === "blocked";
    const enabled = !!s?.clipboard && !s.clipboard.paused;
    let hint = scope.summary;
    if (waiting) hint = "Waiting for clipboard status…";
    else if (blocked) hint = scope.canReceive ? "Text access is receive-only." : "No text recipients.";
    set(clipHint, hint);
    set(clipState, waiting || !s?.clipboard ? "" : enabled ? "On" : "Paused");
    clip.disabled = !s?.clipboard;
    if (waiting) {
      clip.setAttribute("aria-disabled", "true");
      clip.setAttribute("aria-busy", "true");
    } else {
      clip.removeAttribute("aria-disabled");
      clip.removeAttribute("aria-busy");
    }
    clip.setAttribute("aria-checked", String(enabled));
    if (!blocked && doc.activeElement === review) (clip.disabled ? manage : clip).focus?.();
    review.hidden = !blocked;
  }
  clip.setAttribute("role", "switch");
  clip.setAttribute("aria-label", "Clipboard sync");
  clip.setAttribute("aria-describedby", "home-clip-scope");
  const pending = button("pending-transfers", "", () => ctx.show("transfer", { pending: true }));
  share.append(heading, pending, row("Clipboard sync", clipDetails, clipControl, "clipboard"),
    row("Send files", make("p", {}, "Review the file and recipient before sending."), button("choose-files", "Choose files…", () => ctx.chooseFiles()), "files"));
  work.append(desk, inspect, share);
  first.hidden = work.hidden = pairing.hidden = true;
  root.replaceChildren(pairing, first, work);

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
          if (r.from[0] !== rect.device || r.from[1] !== rect.id || r.end <= r.start) continue;
          const vertical = ["left", "right"].includes(r.side);
          const length = vertical ? rect.h : rect.w;
          const edge = make("i", { "data-edge": r.side });
          edge.style[vertical ? "top" : "left"] = (r.start - (vertical ? rect.y : rect.x)) * 100 / length + "%";
          edge.style[vertical ? "height" : "width"] = (r.end - r.start) * 100 / length + "%";
          glass.append(edge);
          edges.push({ edge, target: idOf(s, r.to[0]) });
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
      for (const { edge, target } of edges) edge.hidden = missing || id !== local || target !== picked || !selected?.online;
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
    const reason = controlReason(s, selected, ctx.os);
    const canAsk = showControl(s, selected, ctx.os);
    const needsPermission = needsInputPermission(s, ctx.os);
    const placed = selected && hasDisplay(s, selected);
    const route = needsPermission ? "onboarding" : !s.me.controller ? "settings" : "layout";
    const focused = doc.activeElement;
    take.hidden = !canAsk || !!reason;
    if (ctx.pendingControl?.()) take.setAttribute("aria-disabled", "true");
    else take.removeAttribute("aria-disabled");
    set(take, `Control ${label}`);
    repair.hidden = !canAsk || (!needsPermission && s.me.controller && placed);
    if ((focused === take || focused === repair) && focused.hidden) stations.find(x => x.id === picked)?.key.focus?.();
    repair.setAttribute("data-route", route);
    set(repair, route === "onboarding" ? "System permissions" : route === "settings" ? "Open Settings" : "Arrange displays");
    const hint = picked === local ? "This computer" : !selected ? (displays.unknown(picked)
      ? "This computer is no longer detected. Review its saved displays before removing them."
      : "This computer is part of the saved layout.") : !selected.online ? reason :
      !canAsk ? view.message :
      reason || crossing(s, picked) || "No direct crossing from this computer. Use the Control button or arrange displays.";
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
      pairing.hidden = !(s?.pairing?.open_until > Date.now());
      if (work.hidden) {
        if (hadFocus && !first.hidden) addFirst.focus?.();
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
    unmount() { stopDeviceKeys?.(); observer?.disconnect(); root.replaceChildren(); },
  };
}
