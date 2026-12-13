import { element } from "../lib/dom.js";
import { controlReason, crossing, hasDisplay, needsInputPermission, showControl } from "../lib/control.js";
import { deviceLabel } from "../lib/device-label.js";
import { fitView, globalRects, toView } from "../lib/geometry.js";
import { sessionReceiverLabel, sessionView } from "../lib/session.js";
import { clipboardSummary } from "../lib/sharing.js";

const idOf = (s, id) => id === "self" ? s.me.id : id;
const set = (node, text) => { if (node.textContent !== text) node.textContent = text; };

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
  first.append(make("span", { class: "home-illustration", "aria-hidden": "true" }),
    make("h2", {}, "Add your first device"),
    make("p", {}, "Connect a second computer to share a mouse and keyboard, copy text or send files. You choose which access to allow."),
    button("add-first", "Add device", add),
    button("manual-first", "Connect by address", () => ctx.show("connect", { manual: true })));
  const pairing = button("pairing-active", "Pairing is open · Review or close", add);
  const work = make("div", { class: "home-work" });
  const desk = make("div", { class: "home-desk" });
  const art = make("div", { class: "home-art", "aria-hidden": "true" });
  const names = make("div", { class: "home-names", role: "group", "aria-label": "Select a computer for details" });
  const placement = button("place-displays", "", () => ctx.show("layout"));
  const note = make("p", { class: "home-hint" }, "Select a computer to see controls and permissions.");
  desk.append(art, names, note, placement);

  let s, picked, signature, monitors = [], stations = [];
  const inspect = make("div", { class: "home-inspect" });
  const info = make("div"), name = make("strong"), detail = make("p");
  info.append(name, detail);
  const take = button("control-peer", "", () => { if (!take.hidden && !ctx.pendingControl?.()) ctx.controlPeer(picked); });
  const repair = button("fix-control", "", () => {
    if (repair.getAttribute("data-route") === "onboarding") ctx.show("onboarding");
    else if (repair.getAttribute("data-route") === "settings") ctx.show("settings", { control: true });
    else ctx.show("layout", { device: picked });
  });
  const more = button("device-details", "Device details", () =>
    picked === s.me.id ? ctx.show("settings") : ctx.show("devices", { device: picked }));
  const close = button("close-details", "×", () => {
    const prev = stations.find(x => x.id === picked);
    select(null);
    prev?.key.focus?.();
  });
  close.setAttribute("aria-label", "Close device details");
  inspect.append(info, take, repair, more, close);
  const share = make("div", { class: "home-sharing" });
  const heading = make("div", { class: "home-sharing-title" });
  heading.append(make("h2", {}, "Sharing"), button("manage-sharing", "Manage", () => ctx.show("transfer")));
  const clipHint = make("p", { "data-home-clipboard": "", "aria-live": "polite" });
  const clip = button("toggle-clipboard", "", () => {
    if (!clip.disabled) ctx.toggleClipboard();
  });
  function refreshClipboard() {
    const waiting = ctx.clipboardPending?.();
    set(clipHint, waiting ? "Waiting for clipboard status…" : clipboardSummary(s));
    clip.disabled = !!waiting || !s?.clipboard;
    clip.setAttribute("aria-checked", String(!!s?.clipboard && !s.clipboard.paused));
  }
  clip.setAttribute("role", "switch");
  clip.setAttribute("aria-label", "Clipboard sync");
  const pending = button("pending-transfers", "", () => ctx.show("transfer"));
  share.append(heading, pending, row("Clipboard sync", clipHint, clip, "clipboard"),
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
    const view = fitView(monitors.map(m => m.rect), { w, h }, Math.min(w * .04, 22));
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
    const focused = doc.activeElement;
    const prior = stations.find(x => x.key === focused);
    monitors = [];
    const ids = [...new Set([...rects.map(r => idOf(s, r.device)), s.me.id, ...peers.map(p => p.id)])];
    // Use the same numbering as "Show monitor numbers" in the editor.
    const numbers = new Map();
    for (const d of s.layout?.detected ?? []) {
      for (const m of d.monitors) numbers.set(`${idOf(s, d.device)}:${m.id}`, numbers.size + 1);
    }
    stations = ids.map((id, i) => {
      const key = button("select-device", "", () => select(id));
      key.setAttribute("data-select", id);
      const title = make("strong"), status = make("span");
      key.append(title, status);
      const displays = rects.filter(r => idOf(s, r.device) === id);
      for (const rect of displays) {
        // The named button below is the accessible and keyboard target for
        // the same selection. Exact positions and route spans stay in logical units.
        const screen = make("span", { class: "home-screen", "data-display": rect.id, "data-station": id });
        const glass = make("span", { class: "home-glass", "data-tone": i % 3 });
        const n = numbers.get(`${id}:${rect.id}`);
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
      const labels = displays.map(r => numbers.get(`${id}:${r.id}`)).filter(Boolean).join(", ");
      return { id, key, title, status, labels, placed: displays.length > 0 };
    });
    const singleRow = rects.every((r, i) => !i || r.x >= rects[i - 1].x + rects[i - 1].w);
    art.setAttribute("data-horizontal", String(singleRow));
    art.replaceChildren(...monitors.map(m => m.screen));
    art.hidden = !monitors.length;
    names.replaceChildren(...stations.map(x => x.key));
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
    if (picked !== local && !selected) picked = null;
    const classify = (node, id) => {
      node.setAttribute("data-receiving", String(view.receivers.has(id)));
      node.setAttribute("data-live", String(id === local || !!connections.get(id)?.online));
    };
    for (const { id, screen, edges } of monitors) {
      classify(screen, id);
      screen.setAttribute("data-selected", String(picked === id));
      for (const { edge, target } of edges) edge.hidden = id !== local || target !== picked || !selected?.online;
    }
    stations.forEach(({ id, key, title, status, placed, labels }) => {
      const p = connections.get(id), here = id === local;
      const parts = [];
      if (here) parts.push("This computer");
      if (view.receivers.has(id)) parts.push(sessionReceiverLabel(s, view));
      else if (!here) parts.push(p?.pending_pair ? "Pairing…" : p?.online ? "Connected" : p?.connecting ? "Connecting…" : "Offline");
      if (!placed) parts.push("Unplaced");
      classify(key, id);
      key.setAttribute("aria-pressed", String(picked === id));
      key.setAttribute("data-local-device", String(here));
      set(title, (labels ? labels + " · " : "") + deviceLabel(s, id));
      set(status, parts.join(" · "));
    });
    inspect.hidden = !picked;
    note.hidden = !!picked || !placement.hidden;
    if (!picked) return;
    const label = deviceLabel(s, picked);
    set(name, label);
    set(more, picked === local ? "Settings" : "Device details");
    const reason = controlReason(s, selected, ctx.os);
    const canAsk = showControl(s, selected, ctx.os);
    const needsPermission = needsInputPermission(s, ctx.os);
    const placed = selected && hasDisplay(s, selected);
    const route = needsPermission ? "onboarding" : !s.me.controller ? "settings" : "layout";
    const wasFocused = doc.activeElement === take;
    take.hidden = !canAsk || !!reason;
    if (wasFocused && take.hidden) stations.find(x => x.id === picked)?.key.focus?.();
    if (ctx.pendingControl?.()) take.setAttribute("aria-disabled", "true");
    else take.removeAttribute("aria-disabled");
    set(take, `Control ${label}`);
    repair.hidden = !canAsk || (!needsPermission && s.me.controller && placed);
    repair.setAttribute("data-route", route);
    set(repair, route === "onboarding" ? "System permissions" : route === "settings" ? "Open Settings" : "Arrange displays");
    const hint = picked === local ? "This computer" : !selected?.online ? reason :
      !canAsk ? view.message :
      reason || crossing(s, picked) || "No direct crossing from this computer. Use the Control button or arrange displays.";
    set(detail, hint);
  }

  return {
    refreshClipboard,
    update(next) {
      s = next;
      const peers = s?.peers ?? [];
      first.hidden = !s?.me || !!peers.length;
      work.hidden = !s?.me || !peers.length;
      pairing.hidden = !(s?.pairing?.open_until > Date.now());
      if (work.hidden) {
        picked = null;
        signature = null;
        monitors = [];
        stations = [];
        art.replaceChildren();
        names.replaceChildren();
        return;
      }
      const layout = s.layout ?? {};
      const rects = layout.doc?.devices ? globalRects(layout.doc).filter(r => r.w > 0 && r.h > 0 &&
        (idOf(s, r.device) === s.me.id || peers.some(p => p.id === r.device))) : [];
      rects.sort((a,b) => a.x - b.x || a.y - b.y);
      const nextKey = JSON.stringify([s.me.id, peers.map(p => p.id), rects, layout.routes, layout.detected]);
      if (signature !== nextKey) { signature = nextKey; buildMap(rects, peers); }
      const unplaced = stations.some(d => !d.placed) || layout.doc?.unplaced_monitors?.length > 0;
      placement.hidden = !unplaced;
      set(placement, unplaced ? "Some displays are unplaced · Arrange displays" : "");
      const count = (s.transfers ?? []).filter(t => t.direction === "receive" && ["offered","conflict"].includes(t.state?.type)).length;
      pending.hidden = !count;
      set(pending, `Review ${count} incoming transfer${count === 1 ? "" : "s"}`);
      refreshClipboard();
      refresh();
    },
    unmount() { observer?.disconnect(); root.replaceChildren(); },
  };
}
