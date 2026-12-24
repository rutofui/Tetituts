import { element, liveStatus } from "../lib/dom.js";
import { isComposingKey } from "../lib/keyboard.js";
import { resultListener } from "../lib/state.js";
import { bounds, collisions, fitView, globalRects, overlap, snap, toLogical, toView } from "../lib/geometry.js";
import { displayIndex } from "../lib/displays.js";
import { sessionReceiverLabel, sessionView } from "../lib/session.js";

const PREVIEW_DELAY_MS = 100;
const PREVIEW_TIMEOUT_MS = 5000;
const MAX_HISTORY = 50;
const SNAP_VIEW_PX = 10; // ambang snap dalam piksel peta; dibagi skala jadi satuan logis
const STEP = 10; // panah: 10 piksel logis
const BIG_STEP = 100; // Shift+panah
const KEYS = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] };
const clone = (v) => JSON.parse(JSON.stringify(v));
const emptyDoc = () => ({ version: 2, devices: [], unplaced: [], unplaced_monitors: [] });

// A preview response can outlive the panel that requested it.
let lastPreviewId = Date.now();

const int32 = n => Number.isInteger(n) && n >= -2147483648 && n <= 2147483647;
const uint32 = n => Number.isInteger(n) && n >= 0 && n <= 4294967295;
const counter = n => Number.isSafeInteger(n) && n >= 0;
const peerId = id => typeof id === "string" && /^[0-9a-f]{64}$/.test(id);
const deviceRef = id => id === "self" || peerId(id);
const monitorRef = value => Array.isArray(value) && value.length === 2 && deviceRef(value[0]) && typeof value[1] === "string";
const sizePair = value => Array.isArray(value) && value.length === 2 && value.every(uint32);
function validConflict(c) {
  switch (c?.type) {
    case "overlap": return monitorRef(c.a) && monitorRef(c.b);
    case "monitor_resized": return monitorRef(c.monitor) && sizePair(c.was) && sizePair(c.now);
    case "monitor_unplaced": case "duplicate_monitor": case "invalid_rect": return monitorRef(c.monitor);
    case "device_unplaced": case "duplicate_device": return deviceRef(c.device);
    default: return typeof c?.type === "string" && c.type.length > 0;
  }
}

// The engine can place a newly detected monitor relative to the first
// matching screen on that computer. Resolve references without creating any
// routes in the editor. Only a backend response may supply a crossing.
function routeScreens(doc, detected, conflicts, deviceKey) {
  const screens = new Map();
  const key = (device, id) => deviceKey(device) + ":" + id;
  const unplaced = new Set(doc.unplaced_monitors.map(m => key(m.device, m.id)));
  const sizes = new Map(conflicts.filter(c => c.type === "monitor_resized").map(c => [key(...c.monitor), c.now]));
  const live = new Map(detected.map(d => [deviceKey(d.device), d.monitors]));
  for (const d of doc.devices) {
    const current = live.get(deviceKey(d.device)) ?? [];
    const byId = new Map(current.map(m => [m.id, m]));
    let offset;
    for (const m of d.monitors) {
      const id = key(d.device, m.id);
      if (!m.id || screens.has(id)) continue;
      const [w, h] = sizes.get(id) ?? [m.w, m.h];
      const x = d.x + m.x, y = d.y + m.y;
      screens.set(id, { x, y, w, h });
      const found = byId.get(m.id);
      if (!offset && found?.w && found.h) offset = { x: x - found.x, y: y - found.y };
    }
    const origin = offset ?? d;
    for (const m of current) {
      const id = key(d.device, m.id);
      if (m.id && !screens.has(id) && !unplaced.has(id)) {
        screens.set(id, { x: origin.x + m.x, y: origin.y + m.y, w: m.w, h: m.h });
      }
    }
  }
  return ref => screens.get(key(...ref));
}

function validPreview({ routes, conflicts }, doc, detected, deviceKey) {
  if (!Array.isArray(routes) || !Array.isArray(conflicts) || !conflicts.every(validConflict)) return false;
  if (!routes.length) return true;
  const screen = routeScreens(doc, detected, conflicts, deviceKey);
  return routes.every(r => {
    if (!monitorRef(r?.from) || !monitorRef(r.to) || deviceKey(r.from[0]) === deviceKey(r.to[0]) ||
        !Number.isSafeInteger(r.start) || !Number.isSafeInteger(r.end) || r.start >= r.end) return false;
    const a = screen(r.from), b = screen(r.to);
    if (!a?.w || !a.h || !b?.w || !b.h) return false;
    const within = (left, right) => left <= r.start && r.end <= right;
    const vertical = within(Math.max(a.y, b.y), Math.min(a.y + a.h, b.y + b.h));
    const horizontal = within(Math.max(a.x, b.x), Math.min(a.x + a.w, b.x + b.w));
    switch (r.side) {
      case "left": return a.x === b.x + b.w && vertical;
      case "right": return a.x + a.w === b.x && vertical;
      case "top": return a.y === b.y + b.h && horizontal;
      case "bottom": return a.y + a.h === b.y && horizontal;
      default: return false;
    }
  });
}

// Preserve legitimate conflicts such as zero-sized saved monitors. Check
// metadata before it can enter the next layout_apply as a revision or base.
const utf8 = new TextEncoder();
const positioned = item => int32(item?.x) && int32(item.y);
const validScreens = (group, detected = false) => deviceRef(group?.device) && Array.isArray(group.monitors)
  && group.monitors.every(m => typeof m?.id === "string" && positioned(m) && uint32(m.w) && uint32(m.h)
    && (!detected || (utf8.encode(m.id).length <= 64 && uint32(m.scale_milli) && typeof m.primary === "boolean")));
const validSync = sync => sync == null || (counter(sync.revision) && counter(sync.updated_at_ms)
  && peerId(sync.origin) && (sync.auto === undefined || typeof sync.auto === "boolean"));
const validProfile = p => p == null || (counter(p.count) && typeof p.remembered === "boolean" && typeof p.restored === "boolean");
function validLayout(view, deviceKey, fallbackDetected) {
  const doc = view?.doc;
  const detected = view?.detected === undefined ? fallbackDetected : view.detected;
  return doc?.version === 2 && validSync(doc.sync) && validProfile(view.profile)
    && Array.isArray(doc.devices) && doc.devices.every(d => positioned(d) && validScreens(d))
    && Array.isArray(doc.unplaced) && doc.unplaced.every(peerId)
    && Array.isArray(doc.unplaced_monitors)
    && doc.unplaced_monitors.every(m => deviceRef(m?.device) && typeof m.id === "string")
    && Array.isArray(detected) && detected.every(d => validScreens(d, true))
    && validPreview(view, doc, detected, deviceKey);
}

export function mount(root, ctx) {
  const dom = root.ownerDocument;
  const h = (tag, attrs = {}, ...kids) => {
    const e = element(dom, tag);
    for (const [k, v] of Object.entries(attrs)) {
      if (k === "text") e.textContent = v;
      else if (v !== null && v !== undefined && v !== false) e.setAttribute(k, v === true ? "" : v);
    }
    e.append(...kids);
    return e;
  };

  let active = { doc: emptyDoc(), detected: [], routes: [], conflicts: [] };
  let draft = clone(active.doc);
  let shown = { routes: [], conflicts: [] }; // hanya dari jawaban backend
  let st = ctx.state?.get?.() ?? null; // AppState terakhir (nama, daring, controller)
  let drag = null;
  let busy = false;
  let dead = false;
  let req = 0;
  let timer = null;
  let previewDeadline = null;
  const undo = [], redo = [];
  // Compare a fresh token across asynchronous reads and writes. A monitor
  // can reconnect, then disconnect again before the old reply arrives.
  // Equivalent consecutive snapshots (e.g. transfer progress) keep the token.
  let lastStateLayout = null;
  let displayRead = null;
  let layoutWrite = null;
  let numbering = null;
  const keepDraft = Symbol("keep draft");
  let lastPresentation = null;
  let selected = "";
  let groupOptions = "";
  let legendSignature = "";
  let view = { scale: 1, ox: 0, oy: 0, bx: 0, by: 0 };
  let cardNodes = new Map();
  let trayBtns = Object.create(null); // kunci baris baki -> tombol Tempatkan (untuk memulihkan fokus)
  let loaded = false;
  let incoming = null;
  let baseDetected = null;
  let confirmBase = null;
  const lastSig = new Map(); // deviceKey -> monSig terakhir yang tidak kosong

  const status = h("p", { ...liveStatus, tabindex: "-1", "data-status": true, text: "Loading layout…" });
  const syncBadge = h("p", { class: "layout-sync-status", "data-sync-status": true, ...liveStatus, hidden: true });
  const btn = (action, text) => h("button", { type: "button", "data-action": action, text });
  const bUndo = btn("undo", "Undo");
  const bRedo = btn("redo", "Redo");
  bUndo.setAttribute("aria-keyshortcuts", "Control+Z Meta+Z");
  bRedo.setAttribute("aria-keyshortcuts", "Control+Shift+Z Meta+Shift+Z Control+Y");
  const history = h("div", { class: "layout-history", role: "group", "aria-label": "Draft history" }, bUndo, bRedo);
  const bApply = btn("apply", "Apply");
  const bCancel = btn("cancel", "Cancel");
  const bOverride = btn("override", "Replace latest with my draft");
  const bAuto = btn("auto-arrange", "Auto-arrange");
  const bIdentify = btn("identify", "Show monitor numbers");
  const bLoad = btn("retry-load", "Reload displays");
  bLoad.hidden = true;
  const readLayout = async () => {
    const layout = await ctx.ipc.waitForRead(ctx.ipc.invoke("layout_get"));
    if (!validLayout(layout, deviceKey)) throw new Error(loaded
      ? "The display list is incomplete. Your draft is still here. Try again in a moment."
      : "The display list is incomplete. Select Reload displays to try again.");
    return layout;
  };
  const monitors = h("div", { class: "layout-monitors" });
  const overlay = h("div", { class: "layout-routes", "aria-hidden": "true" });
  const crossingKey = h("span", { class: "layout-crossing-key", text: "Cursor crossing", hidden: true });
  const emptyMap = h("p", { class: "layout-empty", text: "No monitors in this layout yet." });
  const bRetry = btn("retry-preview", "Check again");
  const previewMessage = h("p", { ...liveStatus });
  const previewProblem = h("div", { class: "layout-check-error", hidden: true }, previewMessage, bRetry);
  const noRoute = h("p", { class: "layout-route-warning", "data-no-route": true, ...liveStatus, hidden: true });
  const map = h("div", { class: "layout-map", "data-map": true, role: "group", "aria-label": "Monitor layout map" }, emptyMap, crossingKey, monitors, overlay);
  const legend = h("ul", { class: "layout-legend", "aria-label": "Monitor numbers by device", hidden: true });
  const devList = h("ul", { "data-devices": true, "aria-label": "Devices" });
  const routeList = h("ul", { "data-route-list": true, "aria-label": "Active routes" });
  const conflictList = h("ul", { "data-conflicts": true, "aria-label": "Conflicts" });
  const tray = h("ul", { "data-unplaced": true });
  const unplaced = h("section", {}, h("h3", { text: "Unplaced" }), tray);
  const routesHeading = h("h3", { text: "Cursor crossing edges" });
  const details = h("details", { class: "layout-details" }, h("summary", { text: "Layout details" }), devList, routesHeading, routeList);
  const hint = h("p", { class: "layout-hint", text: "Drag screens together until the edges touch, or use the arrows. Screens on one computer move together." });
  const profileHint = h("span", { "data-profile-hint": true, hidden: true,
    text: " Apply saves this arrangement for the current displays. It returns when you reconnect them." });
  const moveHint = h("span", { id: "layout-move-keys", class: "sr-only",
    text: ` Use the arrow keys to move the device by ${STEP} pixels, Alt and an arrow key by 1 pixel, or Shift and an arrow key by ${BIG_STEP} pixels.` });
  hint.append(profileHint, moveHint);
  const header = h("div", { class: "layout-head" }, h("h2", { text: "Arrange displays" }), syncBadge, history);
  const positionLabel = h("span", { id: "layout-position-label" });
  const positions = ["Left", "Right", "Above", "Below"].map(label => {
    const side = label.toLowerCase();
    const b = btn(`position-${side}`, label);
    b.addEventListener("click", () => positionPeer(side));
    return { side, b };
  });
  const position = h("div", { class: "layout-position", role: "group", "aria-labelledby": "layout-position-label", hidden: true },
    positionLabel, h("div", { class: "layout-sides" }, ...positions.map(p => p.b)));
  const group = h("select", { "aria-label": "Device to move", "data-move-device": true });
  const size = h("select", { "aria-label": "Move by", "data-move-step": true },
    ...[1, STEP, BIG_STEP].map(n => h("option", { value: String(n), text: `${n} px` })));
  size.value = String(STEP);
  const arrows = [["Left", "←"], ["Up", "↑"], ["Down", "↓"], ["Right", "→"]].map(([dir, symbol]) => {
    const b = btn(`move-${dir.toLowerCase()}`, symbol);
    b.setAttribute("aria-label", `Move selected device ${dir.toLowerCase()}`);
    b.setAttribute("data-tooltip", b.getAttribute("aria-label"));
    b.addEventListener("click", () => move(selected, KEYS[`Arrow${dir}`], Number(size.value)));
    return b;
  });
  const controls = h("div", { class: "layout-move", role: "group", "aria-label": "Move displays" },
    h("span", { text: "Move" }), group, size, h("div", { class: "layout-arrows" }, ...arrows));
  group.addEventListener("change", () => selectGroup(group.value));
  const save = h("div", { class: "layout-save" }, bCancel, bApply, bOverride);
  const toolbar = h("div", { class: "layout-toolbar" }, bIdentify, bAuto, status, bLoad, save);
  const footer = h("div", { class: "layout-footer" }, previewProblem, noRoute, conflictList, unplaced, details);
  root.replaceChildren(header, hint, map, legend, position, controls, toolbar, footer);

  const say = (text, error = false) => {
    if (dead) return;
    status.textContent = text;
    if (error) status.setAttribute("data-error", ""); else status.removeAttribute("data-error");
  };
  const fail = (e) => {
    if (dead) return;
    const text = e?.message ?? String(e);
    say(text, true);
    ctx.notify(text);
  };

  const peer = (id) => st?.peers?.find((p) => p.id === id);
  let displays = displayIndex(st, active);
  const nameOf = (id) => displays.name(id);
  const isController = (id) => (id === "self" ? !!st?.me?.controller : st?.controlled_by?.peer === id);
  const isOffline = (id) => id !== "self" && peer(id)?.online === false;
  const deviceKey = (id) => id === st?.me?.id ? "self" : id;
  const screenLabel = (device, id) => {
    const number = displays.number(device, id);
    return number ? `Monitor ${number}` : "Saved monitor";
  };
  const monName = ([device, id]) => `${screenLabel(device, id)} (${nameOf(device)})`;

  const rectsNow = () => globalRects(draft);
  // With several computers, placement always acts on the selected one.
  // Both ends need a single screen that matches the current hardware.
  // This describes the draft's geometry. Crossing routes still come from the engine.
  function screenPair(rects) {
    if (!loaded || !st?.me?.id || incoming || active.conflicts.length || shown.conflicts.length ||
        !baseDetected || active.detected.length !== draft.devices.length || draft.devices.length < 2 ||
        draft.unplaced.length || draft.unplaced_monitors.length) return null;
    const local = rects.find(r => deviceKey(r.device) === "self");
    const other = rects.find(r => deviceKey(r.device) !== "self" &&
      (draft.devices.length === 2 || r.device === selected));
    const remote = other && peer(other.device);
    if (!local || !remote?.online || remote.pending_pair) return null;
    for (const r of [local, other]) {
      if (rects.filter(item => item.device === r.device).length !== 1) return null;
      const list = active.detected.find(d => deviceKey(d.device) === deviceKey(r.device))?.monitors;
      if (list?.length !== 1 || list[0].id !== r.id || list[0].w !== r.w || list[0].h !== r.h ||
          r.w <= 0 || r.h <= 0) return null;
    }
    let side = "";
    if (other.y < local.y + local.h && local.y < other.y + other.h) {
      if (other.x + other.w === local.x) side = "left";
      if (other.x === local.x + local.w) side = "right";
    } else if (other.x < local.x + local.w && local.x < other.x + other.w) {
      if (other.y + other.h === local.y) side = "above";
      if (other.y === local.y + local.h) side = "below";
    }
    return { local, other, side, rects };
  }
  function placement({ local, other, side: current, rects }, side) {
    if (side === current) return other; // Preserve custom offsets on the current edge.
    const x = local.x + (side === "left" ? -other.w : side === "right" ? local.w : Math.trunc((local.w - other.w) / 2));
    const y = local.y + (side === "above" ? -other.h : side === "below" ? local.h : Math.trunc((local.h - other.h) / 2));
    const target = { ...other, x, y };
    const occupied = rects.find(r => r.device !== other.device && overlap(r, target));
    return { x, y, occupied };
  }
  function updatePosition(rects) {
    // Showing a new row during a drag would change the projection under the pointer.
    if (drag) {
      for (const { b } of positions) b.setAttribute("aria-disabled", "true");
      return;
    }
    const pair = screenPair(rects);
    const restoreFocus = !pair && position.contains(dom.activeElement);
    position.hidden = !pair;
    if (restoreFocus) (incoming ? bCancel : bAuto).focus?.();
    if (!pair) return;
    const label = `Where is ${nameOf(pair.other.device)} relative to this computer?`;
    if (positionLabel.textContent !== label) positionLabel.textContent = label;
    for (const { side, b } of positions) {
      const { occupied } = placement(pair, side);
      b.setAttribute("aria-pressed", String(side === pair.side));
      b.setAttribute("aria-disabled", String(busy || !!occupied));
      if (occupied) {
        const message = `${b.textContent} is occupied by ${nameOf(occupied.device)}`;
        b.setAttribute("aria-label", message);
        b.setAttribute("data-tooltip", message);
      } else {
        b.removeAttribute("aria-label");
        b.removeAttribute("data-tooltip");
      }
    }
  }
  function positionPeer(side) {
    if (dead || busy || drag) return;
    const pair = screenPair(rectsNow());
    if (!pair || pair.side === side) return;
    const { other } = pair;
    const { x, y, occupied } = placement(pair, side);
    if (occupied) return say(`${nameOf(occupied.device)} is already there. Choose another side or drag the display to a free spot.`, true);
    selectGroup(other.device);
    setDraft(shift(draft, other.device, x - other.x, y - other.y));
    sayDraft();
  }
  function selectGroup(id, rects = rectsNow()) {
    selected = id;
    if (group.value !== selected) group.value = selected;
    for (const { card } of cardNodes.values()) {
      const pressed = String(card.getAttribute("data-device") === selected);
      if (card.getAttribute("aria-pressed") !== pressed) card.setAttribute("aria-pressed", pressed);
    }
    for (const row of legend.children) {
      if (row.getAttribute("data-legend-device") === selected) row.setAttribute("data-selected", "");
      else row.removeAttribute("data-selected");
    }
    for (const b of arrows) b.setAttribute("aria-disabled", String(!selected || busy || !!drag));
    updatePosition(rects);
  }
  function updateGroups(rects) {
    controls.hidden = !rects.length;
    const ids = [...new Set(rects.map(r => r.device))];
    const options = ids.map(id => [id, nameOf(id)]);
    const signature = JSON.stringify(options);
    if (signature !== groupOptions) {
      groupOptions = signature;
      group.replaceChildren(h("option", { value: "", text: "Select a device" }),
        ...options.map(([value, text]) => h("option", { value, text })));
    }
    selectGroup(ids.includes(selected) ? selected : "", rects);
  }
  // Keep full names and session labels outside the projected rectangles, even
  // for a portrait screen or a group too small to hold anything but a number.
  function updateLegend(devices, receiver) {
    const rows = devices.map(({ device, monitors }) => {
      const numbers = monitors.map(m => displays.number(device, m.id));
      const missing = monitors.filter(m => displays.missing(device, m.id)).map(m => m.id);
      const local = deviceKey(device) === "self";
      const receiving = receiver(device);
      const status = displays.unknown(device) ? "Not detected" : local ? "This computer" :
        peer(device)?.connecting && !peer(device).online ? "Connecting…" : isOffline(device) ? "Offline" :
        !receiving && peer(device)?.online ? "Connected" : "";
      return { device, numbers: numbers.join(", "), name: nameOf(device), status, receiving, missing };
    });
    const signature = JSON.stringify([rows, busy, !!incoming]);
    if (signature === legendSignature) return;
    legendSignature = signature;
    legend.hidden = !rows.length;
    legend.replaceChildren(...rows.map(({ device, numbers, name, status, receiving, missing }) =>
      h("li", { "data-legend-device": device },
        h("strong", { text: `${numbers} · ${name}` }),
        h("span", { "data-connected": status === "Connected", text: status }),
        ...(receiving ? [h("span", { "data-badge": "receiver", text: receiving })] : []),
        ...missing.map(id => {
          const remove = btn("remove-display", `Remove ${screenLabel(device, id)}`);
          remove.setAttribute("aria-label", `${remove.textContent} from ${name} in this draft. Display not detected.`);
          remove.setAttribute("data-tooltip", "Remove this undetected display from the draft. Select Apply to save.");
          remove.disabled = busy || !!incoming;
          remove.addEventListener("click", () => removeDisplay(device, id));
          return remove;
        }))));
  }
  function computeView(rects) {
    const b = bounds(rects);
    const wide = b ? { x: b.x - b.w / 4, y: b.y - b.h / 4, w: b.w * 1.5, h: b.h * 1.5 } : [];
    return fitView(wide, { w: map.clientWidth || 800, h: map.clientHeight || 420 }, 8);
  }

  const conflictText = (c) => {
    switch (c.type) {
      case "monitor_unplaced": return `Place ${monName(c.monitor)} so the cursor can reach it.`;
      case "monitor_resized": return `${monName(c.monitor)} changed size from ${c.was?.join("×")} to ${c.now?.join("×")}. Check its position.`;
      case "duplicate_device": return `Device ${nameOf(c.device)} appears more than once.`;
      case "duplicate_monitor": return `${monName(c.monitor)} appears more than once.`;
      case "device_unplaced": return `Place ${nameOf(c.device)} in the layout.`;
      case "invalid_rect": return `${monName(c.monitor)} has an invalid size.`;
      case "overlap": return `${monName(c.a)} and ${monName(c.b)} overlap.`;
      default: return "Check the monitor arrangement.";
    }
  };

  function render(focusKey) {
    if (dead) return;
    const session = sessionView(st, ctx.os);
    const receiver = id => session.receivers.has(id === "self" ? st?.me?.id : id)
      ? sessionReceiverLabel(st, session) : "";
    const explicitFocus = focusKey !== undefined;
    // Kartu dan baki dibangun ulang: pertahankan fokus elemen yang sedang aktif.
    const a = dom.activeElement;
    let trayKey = null;
    if (focusKey === undefined && a) {
      if ([...monitors.children].includes(a)) focusKey = `${a.getAttribute("data-device")}:${a.getAttribute("data-monitor")}`;
      else trayKey = Object.keys(trayBtns).find((k) => trayBtns[k] === a) ?? null;
    }
    const rects = rectsNow();
    const placedDevices = new Set(draft.devices.map((d) => deviceKey(d.device)));
    const unplacedDevices = new Set(draft.unplaced.map(deviceKey).filter((id) => !placedDevices.has(id)));
    const listedDevices = new Set([
      ...placedDevices,
      ...draft.unplaced_monitors.map((m) => deviceKey(m.device)),
    ]);
    // layout_view mengirim urutan identifikasi fisik: lokal, lalu peer menurut ID.
    displays = displayIndex(st, active);
    for (const { device, monitors } of active.detected) {
      const id = deviceKey(device);
      if (monitors.length && !listedDevices.has(id)) unplacedDevices.add(id);
    }
    hint.hidden = !rects.length;
    emptyMap.hidden = !loaded || rects.length > 0;
    unplaced.hidden = !unplacedDevices.size && !draft.unplaced_monitors.length;
    details.hidden = !draft.devices.length && !shown.routes.length;
    routesHeading.hidden = !shown.routes.length;
    const online = active.detected.filter((d) => d.monitors.length && !isOffline(d.device) && placedDevices.has(deviceKey(d.device)));
    const reachable = new Set(["self"]);
    previewProblem.hidden = bRetry.hidden = !shown.error;
    if (shown.error && shown.error !== previewMessage.textContent) previewMessage.textContent = shown.error;
    bRetry.setAttribute("aria-disabled", String(busy || !!drag));
    if (loaded && !drag && !shown.pending && !shown.error && online.some((d) => deviceKey(d.device) === "self")) {
      let count;
      do {
        count = reachable.size;
        for (const route of shown.routes) {
          if (reachable.has(deviceKey(route.from[0]))) reachable.add(deviceKey(route.to[0]));
        }
      } while (count !== reachable.size);
      const missing = online.filter((d) => !reachable.has(deviceKey(d.device)));
      noRoute.hidden = missing.length === 0;
      const warning = missing.length ? `The cursor cannot reach ${missing.map((d) => nameOf(d.device)).join(", ")} from this computer. Move the screens until their edges touch so the cursor can cross.` : "";
      if (noRoute.textContent !== warning) noRoute.textContent = warning;
    } else noRoute.hidden = true;
    view = drag ? drag.view : computeView(rects);
    const hit = collisions(rects);
    const cards = Object.create(null);
    const nextNodes = new Map();
    const nextCards = [];
    // Follow the on-screen order like Home, without reshuffling during a drag.
    const screens = drag ? globalRects(drag.start) : [...rects];
    const order = [...new Set(screens.sort((a, b) => a.x - b.x || a.y - b.y).map(r => r.device))];
    const devices = draft.devices.filter(d => d.monitors.length)
      .sort((a, b) => order.indexOf(a.device) - order.indexOf(b.device));
    for (const r of rects) {
      const key = `${r.device}:${r.id}`;
      const v = toView(r, view);
      const missing = displays.missing(r.device, r.id);
      const offline = missing || isOffline(r.device);
      const availability = missing ? "Not detected" : peer(r.device)?.connecting && offline ? "Connecting…" : offline ? "Offline" : "";
      const controller = isController(r.device);
      const receiving = missing ? "" : receiver(r.device);
      const colliding = hit && rects.some((o) => o.device !== r.device && overlap(o, r));
      const dragging = drag?.device === r.device;
      const dName = deviceKey(r.device) === "self" && st?.me?.name
        ? `${nameOf(r.device)} · This computer` : nameOf(r.device);
      let entry = cardNodes.get(key);
      if (!entry) {
        const card = h("button", { type: "button", tabindex: "0", "data-device": r.device, "data-monitor": r.id,
          "aria-describedby": "layout-move-keys" });
        const title = h("strong");
        const bRecv = h("span", { "data-badge": "receiver" });
        const bOff = h("span", { "data-badge": "offline", text: "Offline" });
        const bCol = h("span", { "data-badge": "bentrok", text: "Overlap" });
        card.addEventListener("pointerdown", (ev) => startDrag(ev, r.device, r.id));
        card.addEventListener("keydown", (ev) => nudge(ev, r.device, key));
        card.addEventListener("click", () => { if (!dead && !busy && !drag) selectGroup(r.device); });
        entry = { card, title, bRecv, bOff, bCol, sig: "" };
      }
      const cls = `layout-card${offline ? " offline" : ""}${colliding ? " collision" : ""}${dragging ? " dragging" : ""}`;
      if (entry.card.getAttribute("class") !== cls) entry.card.setAttribute("class", cls);
      const label = screenLabel(r.device, r.id);
      if (entry.title.textContent !== label) entry.title.textContent = label;
      entry.card.setAttribute("data-tone", String(order.indexOf(r.device) % 3));
      entry.card.setAttribute("data-tooltip", [label, dName, availability].filter(Boolean).join(" · "));
      entry.title.setAttribute("data-n", label.replace(/^Monitor /, ""));
      if (v.w < 56 || v.h < 48) entry.card.setAttribute("data-narrow", "");
      else entry.card.removeAttribute("data-narrow");
      if (v.w < 176 || v.h < 106) entry.card.setAttribute("data-compact", "");
      else entry.card.removeAttribute("data-compact");
      entry.card.setAttribute("data-x", String(r.x));
      entry.card.setAttribute("data-y", String(r.y));
      entry.card.setAttribute("data-w", String(r.w));
      entry.card.setAttribute("data-h", String(r.h));
      // Keep the monitor number and badge together for speech input.
      const caption = [label, colliding ? "Overlap" : receiving || availability].filter(Boolean).join(" ");
      const details = [dName, controller && "controller", colliding && receiving,
        (colliding || receiving) && availability].filter(Boolean).join(", ");
      entry.card.setAttribute("aria-label", `${caption}, ${details}`);
      const bSig = `${receiving}:${availability}:${colliding ? 1 : 0}`;
      if (entry.sig !== bSig) {
        entry.sig = bSig;
        const kids = [entry.title];
        if (receiving) {
          entry.card.setAttribute("data-receiving", "");
          entry.bRecv.textContent = receiving;
          kids.push(entry.bRecv);
        } else entry.card.removeAttribute("data-receiving");
        if (offline) {
          entry.bOff.textContent = availability;
          kids.push(entry.bOff);
        }
        if (colliding) kids.push(entry.bCol);
        entry.card.replaceChildren(...kids.flatMap((node, i) => i ? [dom.createTextNode(" "), node] : [node]));
      }
      Object.assign(entry.card.style, { left: `${v.x}px`, top: `${v.y}px`, width: `${v.w}px`, height: `${v.h}px` });
      nextNodes.set(key, entry);
      nextCards.push(entry.card);
      cards[key] = entry.card;
    }
    cardNodes = nextNodes;
    if (nextCards.length !== monitors.children.length || nextCards.some((c, i) => monitors.children[i] !== c)) {
      monitors.replaceChildren(...nextCards);
    }
    if (explicitFocus && cards[focusKey]) selected = cards[focusKey].getAttribute("data-device");
    updateLegend(devices, receiver);
    updateGroups(rects);
    if (cards[focusKey] !== dom.activeElement) cards[focusKey]?.focus?.();

    devList.replaceChildren(
      ...draft.devices.map((d) =>
        h("li", { "data-device-row": d.device },
          h("strong", { text: nameOf(d.device) }),
          h("span", { text: ` · ${d.monitors.length} monitor${d.monitors.length === 1 ? "" : "s"}` }),
          ...(receiver(d.device) ? [h("span", { "data-badge": "receiver", text: " · " + receiver(d.device) })] : []),
          ...(isController(d.device) ? [h("span", { "data-badge": "pengendali", text: " · Controller" })] : []),
          ...(displays.unknown(d.device) ? [h("span", { text: " · Not detected" })] :
            isOffline(d.device) ? [h("span", { "data-badge": "offline", text: peer(d.device)?.connecting ? " · Connecting…" : " · Offline" })] : []),
        )),
    );

    crossingKey.hidden = !shown.routes.length;
    const screen = shown.routes.length && routeScreens(draft, active.detected, shown.conflicts, deviceKey);
    overlay.replaceChildren(...shown.routes.map(rt => routeBar(rt, screen(rt.from))));
    routeList.replaceChildren(
      ...shown.routes.map((rt) => h("li", { text: `${monName(rt.from)} → ${monName(rt.to)}, ${rt.side} edge` })),
    );
    conflictList.replaceChildren(...shown.conflicts.map((c) => h("li", { "data-conflict": c.type, text: conflictText(c) })));

    trayBtns = Object.create(null);
    tray.replaceChildren(
      ...Array.from(unplacedDevices, (id) => trayRow(`d:${id}`, { "data-unplaced-device": id }, nameOf(id), () => place(id))),
      ...draft.unplaced_monitors.map((m) =>
        trayRow(`m:${m.device}:${m.id}`, { "data-unplaced-monitor": `${m.device}:${m.id}` }, monName([m.device, m.id]), () => place(m.device, m.id))),
    );
    // Baris yang terfokus hilang: jatuh ke tombol baki pertama, atau Terapkan bila baki kosong.
    if (trayKey !== null) (trayBtns[trayKey] ?? Object.values(trayBtns)[0] ?? bApply).focus?.();
    const isDraft = dirty();
    if (isDraft) syncBadge.setAttribute("data-draft", "");
    else syncBadge.removeAttribute("data-draft");
    const syncMeta = isDraft ? null : active.doc?.sync;
    const profile = active.profile;
    profileHint.hidden = !profile;
    const changedMonitors = incoming && displaysChanged(incoming);
    if (incoming) {
      syncBadge.textContent = changedMonitors ? "Displays changed. Reload to continue." : "A newer layout is available. Your draft is preserved.";
      syncBadge.hidden = false;
    } else if (profile && !isDraft) {
      const label = profile.restored ? "Display profile restored"
        : profile.remembered ? "Display profile saved" : "New display combination";
      const count = profile.count > 0 ? ` · ${profile.count} saved ${profile.count === 1 ? "profile" : "profiles"}` : "";
      const text = label + count;
      if (syncBadge.textContent !== text) syncBadge.textContent = text;
      syncBadge.hidden = false;
    } else if (syncMeta && typeof syncMeta === "object") {
      syncBadge.textContent = syncMeta.auto
        ? "Automatically arranged and saved on this computer"
        : "Saved on this computer";
      syncBadge.hidden = false;
    } else if (loaded && isDraft) {
      syncBadge.textContent = "Local draft. Select Apply to save.";
      syncBadge.hidden = false;
    } else {
      syncBadge.textContent = "";
      syncBadge.hidden = true;
    }
    bUndo.setAttribute("aria-disabled", String(busy || !!drag || !undo.length));
    bRedo.setAttribute("aria-disabled", String(busy || !!drag || !redo.length));
    const canAutoArrange = !busy && !drag && (active.detected ?? []).some((d) => Array.isArray(d.monitors) && d.monitors.length > 0);
    bAuto.setAttribute("aria-disabled", canAutoArrange ? "false" : "true");
    // aria-disabled, bukan disabled: tombol terfokus yang di-disable menjatuhkan fokus ke body. Klik saat
    // busy ditolak oleh guard di handler.
    // Tanpa perubahan, Terapkan dan Batal tidak melakukan apa pun: tampilkan nonaktif.
    if (layoutWrite?.delayed) {
      bOverride.hidden = true;
      bApply.hidden = false;
      bApply.textContent = "Check saved layout";
      bCancel.textContent = "Keep editing";
      bCancel.setAttribute("aria-disabled", "false");
      bApply.setAttribute("aria-disabled", String(layoutWrite.checking));
      if (layoutWrite.checking) bApply.setAttribute("aria-busy", "true");
      else bApply.removeAttribute("aria-busy");
      if (a === bOverride) bApply.focus?.();
      return;
    }
    if (bApply.textContent !== "Apply") bApply.textContent = "Apply";
    bApply.hidden = !!incoming;
    bOverride.hidden = !incoming || !!changedMonitors;
    if ((a === bApply && bApply.hidden) || (a === bOverride && bOverride.hidden)) {
      (incoming ? bCancel : bApply).focus?.();
    }
    bOverride.textContent = confirmBase ? "Confirm replacement" : "Replace latest with my draft";
    bCancel.textContent = incoming ? "Reload latest layout" : "Cancel";
    bOverride.setAttribute("aria-disabled", String(busy || !!drag));
    const idle = busy || (!isDraft && !incoming);
    bApply.setAttribute("aria-disabled", String(idle || !!incoming || !!drag));
    bCancel.setAttribute("aria-disabled", String(idle));
  }

  function trayRow(key, attrs, label, onPlace) {
    const b = h("button", { type: "button", text: "Place", disabled: busy });
    b.addEventListener("click", onPlace);
    trayBtns[key] = b;
    return h("li", attrs, h("span", { text: label }), b);
  }

  // Sorotan = segmen dari backend; panel hanya memosisikan berdasarkan koordinat start/end global.
  function routeBar(rt, r) {
    const bar = h("div", {
      class: "layout-route",
      "data-route": true,
      "data-from-device": rt.from[0], "data-from-monitor": rt.from[1],
      "data-to-device": rt.to[0], "data-to-monitor": rt.to[1],
      "data-side": rt.side, "data-start": rt.start, "data-end": rt.end,
    });
    // Draw against the same physical edge that passed preview validation.
    if (r) {
      const horizontal = rt.side === "left" || rt.side === "right";
      const edge = rt.side === "right" ? r.x + r.w : rt.side === "bottom" ? r.y + r.h : horizontal ? r.x : r.y;
      const p = horizontal
        ? toView({ x: edge, y: rt.start, w: 0, h: rt.end - rt.start }, view)
        : toView({ x: rt.start, y: edge, w: rt.end - rt.start, h: 0 }, view);
      Object.assign(bar.style, horizontal
        ? { left: `${p.x - 3}px`, top: `${p.y}px`, width: "6px", height: `${p.h}px` }
        : { left: `${p.x}px`, top: `${p.y - 3}px`, width: `${p.w}px`, height: "6px" });
    }
    return bar;
  }

  // --- draf dan pratinjau backend ---
  const shift = (doc, device, dx, dy) => {
    const next = clone(doc);
    const d = next.devices.find((x) => x.device === device);
    d.x += dx;
    d.y += dy;
    return next;
  };

  function invalidatePreviews() {
    clearTimeout(timer);
    clearTimeout(previewDeadline);
    timer = previewDeadline = null;
    req = ++lastPreviewId;
  }
  function previewFailed(r) {
    if (dead || req !== r || !shown.pending || drag || busy) return;
    invalidatePreviews();
    shown = { routes: [], conflicts: [], error: "Could not check cursor crossing edges. Your layout is still here." };
    render();
  }
  function schedulePreview(immediate = false) {
    invalidatePreviews();
    shown = { routes: [], conflicts: [], pending: true };
    const r = req;
    const send = async () => {
      timer = null;
      if (dead || r !== req || drag || busy) return;
      previewDeadline = setTimeout(() => previewFailed(r), PREVIEW_TIMEOUT_MS);
      previewDeadline.unref?.();
      try {
        const ready = previews.active || await previews.ready(PREVIEW_TIMEOUT_MS);
        if (dead || req !== r || drag || busy || !shown.pending) return;
        if (!ready) return previewFailed(r);
        shown.sent = true;
        await ctx.ipc.invoke("layout_preview", { req: r, doc: clone(draft) });
      } catch { previewFailed(r); }
    };
    if (immediate) send();
    else timer = setTimeout(send, PREVIEW_DELAY_MS);
  }

  // Each completed gesture is one reversible operation. History belongs
  // to the current edit only, never to a newer layout from the engine.
  function setDraft(next, focusKey, before = draft, immediate = false) {
    if (canon(next) !== canon(before)) {
      undo.push(before);
      if (undo.length > MAX_HISTORY) undo.shift();
      redo.length = 0;
      confirmBase = null;
    }
    draft = next;
    schedulePreview(immediate);
    render(focusKey);
  }
  function restoreDraft(from, to) {
    if (dead || busy || drag || !from.length) return;
    to.push(draft);
    draft = from.pop();
    confirmBase = null;
    if (dirty()) schedulePreview();
    else {
      invalidatePreviews();
      shown = { routes: active.routes, conflicts: active.conflicts };
    }
    render();
    sayDraft();
  }
  function clearHistory() {
    undo.length = redo.length = 0;
  }
  bUndo.addEventListener("click", () => restoreDraft(undo, redo));
  bRedo.addEventListener("click", () => restoreDraft(redo, undo));
  bRetry.addEventListener("click", () => {
    if (dead || drag || busy || !shown.error) return;
    schedulePreview(true);
    render();
    status.focus?.();
  });
  function removeDisplay(device, id) {
    if (dead || drag || busy || incoming || !displays.missing(device, id)) return;
    const next = clone(draft);
    const group = next.devices.find(d => d.device === device);
    if (!group?.monitors.some(m => m.id === id)) return;
    group.monitors = group.monitors.filter(m => m.id !== id);
    if (!group.monitors.length) next.devices = next.devices.filter(d => d !== group);
    next.unplaced_monitors = next.unplaced_monitors.filter(m => m.device !== device || m.id !== id);
    const label = screenLabel(device, id);
    setDraft(next);
    say(`${label} removed from draft. Apply to save or Cancel to restore.`);
    status.focus?.();
  }
  // Isi tata letak yang dapat disunting, tanpa metadata `sync` dan tanpa bergantung pada
  // urutan properti/perangkat/monitor: Susun otomatis yang menghasilkan susunan identik
  // bukan perubahan (Terapkan akan menandai tata letak manual dan menyinkronkannya ulang).
  const canon = (d) => JSON.stringify({
    devices: (d?.devices ?? []).map((g) => ({
      device: g.device, x: g.x, y: g.y,
      monitors: (g.monitors ?? []).map((m) => [m.id, m.x, m.y, m.w, m.h]).sort((a, b) => String(a[0]).localeCompare(String(b[0]))),
    })).sort((a, b) => String(a.device).localeCompare(String(b.device))),
    unplaced: [...(d?.unplaced ?? [])].map(String).sort(),
    unplaced_monitors: (d?.unplaced_monitors ?? []).map((m) => `${m.device}:${m.id}`).sort(),
  });
  const dirty = () => canon(draft) !== canon(active.doc);
  // Pesan status mengikuti draf yang sama dengan tombol Terapkan/Batal: gerakan yang kembali ke
  // posisi tersimpan tidak diumumkan sebagai perubahan.
  const sayDraft = () => say(dirty() ? "Changes are unsaved." : "Restored the saved layout.");
  const previews = resultListener(ctx.ipc, ctx.ipc.EVENTS.layout_preview, ev => {
    if (dead || ev?.req !== req || drag || busy || !shown.sent) return;
    if (!validPreview(ev, draft, active.detected, deviceKey)) return previewFailed(req);
    invalidatePreviews();
    shown = { routes: ev.routes, conflicts: ev.conflicts };
    render();
  });

  // Susunan aktif selalu mengikuti backend; draf pengguna hanya diganti lewat load().
  function setActive(l) {
    active = { profile: l.profile, doc: l.doc ?? emptyDoc(), detected: l.detected ?? active.detected, routes: l.routes ?? [], conflicts: l.conflicts ?? [] };
    for (const d of active.detected) if (d.monitors?.length) lastSig.set(deviceKey(d.device), monSig(d));
  }
  function load(l) {
    if (dead) return;
    incoming = confirmBase = null;
    if (!loaded) {
      if (dom.activeElement === bLoad) bAuto.focus?.();
      bLoad.hidden = true;
      say("");
    }
    loaded = true;
    clearHistory();
    if (status.textContent === "Loading layout…") say("");
    setActive(l);
    baseDetected = Array.isArray(l.detected) ? clone(l.detected) : null;
    draft = clone(active.doc);
    shown = { routes: active.routes, conflicts: active.conflicts };
    invalidatePreviews();
    render();
  }

  // Layar perangkat yang sama berubah (monitor dicolok/dicabut, resolusi): draf lama tidak lagi
  // cocok dengan monitor nyata. Perangkat yang hanya muncul/hilang (peer daring/luring, daftar
  // kosong) bukan perubahan layar, kecuali ia kembali dengan monitor yang berbeda.
  const monSig = d => JSON.stringify(d.monitors
    .map(m => [m.id, m.x, m.y, m.w, m.h, m.scale_milli, m.primary])
    .sort((a, b) => a[0].localeCompare(b[0])));
  const displaysChanged = (l) => (l.detected ?? []).some((d) => {
    const old = lastSig.get(deviceKey(d.device));
    return !!old && !!d.monitors?.length && old !== monSig(d);
  });
  function preserveMonitorChange(layout) {
    if (!layout || !displaysChanged(layout)) return false;
    incoming = layout;
    confirmBase = null;
    say("The monitors changed. Your draft is preserved. Reload the latest layout before editing these displays.");
    return true;
  }
  function receive(l) {
    if (layoutWrite?.delayed && canon(l.doc) === canon(layoutWrite.payload.doc)) layoutWrite.finish(l);
    if (!drag && !busy && !dirty() && !incoming) return load(l);
    const changed = displaysChanged(l) || JSON.stringify(l.doc) !== JSON.stringify(active.doc);
    const topologyChanged = baseDetected && l.detected && JSON.stringify(l.detected) !== JSON.stringify(baseDetected);
    if (changed || topologyChanged) {
      incoming = l;
      confirmBase = null;
      say(displaysChanged(l)
        ? "The monitors changed. Your draft is preserved. Reload the latest layout before editing these displays."
        : "Layout changed on this or another device. Your draft is preserved. Reload the latest layout or replace it with your draft.");
    } else {
      if (incoming) {
        sayDraft();
        // Reload becomes Cancel. A second activation must not discard the draft.
        if (dom.activeElement === bCancel) status.focus?.();
      }
      incoming = confirmBase = null;
      setActive(l);
    }
    render();
  }

  // --- drag kelompok (hanya pointer pertama yang memiliki drag) ---
  function startDrag(ev, device, monitorId) {
    if (dead || drag || busy || ev.button !== 0) return;
    drag = {
      pointerId: ev.pointerId,
      device,
      monitor: monitorId,
      x: ev.clientX,
      y: ev.clientY,
      moved: false,
      start: clone(draft),
      valid: clone(draft),
      startShown: clone(shown),
      view: computeView(rectsNow()),
    };
    invalidatePreviews();
    try {
      map.setPointerCapture?.(ev.pointerId);
    } catch {
      drag = null;
      if (shown.pending) schedulePreview();
      say("Could not start moving the display. Drag again or use the arrow keys.", true);
      return;
    }
    selectGroup(device);
    for (const e of cardNodes.values()) if (e.card.getAttribute("data-device") === device) e.card.classList?.add?.("dragging");
    ev.preventDefault?.();
  }
  map.addEventListener("pointermove", (ev) => {
    if (dead || !drag || ev.pointerId !== drag.pointerId) return;
    if (!drag.moved && ev.clientX === drag.x && ev.clientY === drag.y) return;
    drag.moved = true;
    shown = { routes: [], conflicts: [] };
    const { dx, dy } = toLogical(ev.clientX - drag.x, ev.clientY - drag.y, drag.view);
    let next = shift(drag.start, drag.device, dx, dy);
    const s = snap(globalRects(next), drag.device, Math.max(1, Math.round(SNAP_VIEW_PX / drag.view.scale)));
    next = shift(next, drag.device, s.dx, s.dy);
    draft = next;
    if (collisions(globalRects(next))) {
      say("The monitors overlap. Release to return to the previous position.", true);
    } else {
      drag.valid = clone(next);
      sayDraft();
    }
    render();
  });
  function finishDrag(cancel) {
    if (dead || !drag) return;
    const { pointerId, device, monitor, moved, start, valid, startShown } = drag;
    const invalid = collisions(globalRects(draft));
    drag = null;
    if (map.hasPointerCapture?.(pointerId)) map.releasePointerCapture(pointerId);
    const focusTarget = `${device}:${monitor ?? valid.devices.find((d) => d.device === device)?.monitors[0]?.id}`;
    if (!cancel && !moved) {
      if (shown.pending) schedulePreview();
      render(focusTarget);
      return;
    }
    if (cancel) {
      draft = start;
      invalidatePreviews();
      shown = dirty() ? startShown : { routes: active.routes, conflicts: active.conflicts };
      if (shown.pending) schedulePreview();
      render(focusTarget);
      say("Move canceled.");
      return;
    }
    setDraft(valid, focusTarget, start);
    if (invalid) say("The monitors overlap. Restored the previous position.", true);
    else sayDraft();
  }
  for (const [type, cancel] of [["pointerup", false], ["pointercancel", true], ["lostpointercapture", true]]) {
    map.addEventListener(type, (ev) => { if (drag && ev.pointerId === drag.pointerId) finishDrag(cancel); });
  }
  const onKey = (ev) => {
    if (ev.defaultPrevented || isComposingKey(ev)) return;
    if (ev.key === "Escape" && drag) { ev.preventDefault?.(); finishDrag(true); return; }
    if (root.hidden || !root.contains(ev.target) || ev.altKey ||
        !(ev.ctrlKey || ev.metaKey) || ev.target?.isContentEditable ||
        ["INPUT", "TEXTAREA", "SELECT"].includes(ev.target?.tagName)) return;
    const key = ev.key?.toLowerCase();
    if (key !== "z" && !(key === "y" && ev.ctrlKey && !ev.shiftKey)) return;
    ev.preventDefault?.();
    if (key === "y" || ev.shiftKey) restoreDraft(redo, undo);
    else restoreDraft(undo, redo);
  };
  dom.addEventListener("keydown", onKey);

  function nudge(ev, device, key) {
    const v = KEYS[ev.key];
    if (!v || busy || drag || ev.defaultPrevented || isComposingKey(ev)) return;
    ev.preventDefault?.();
    const step = ev.altKey ? 1 : ev.shiftKey ? BIG_STEP : STEP;
    selectGroup(device);
    move(device, v, step, key);
  }
  function move(device, v, step, key) {
    if (dead || busy || drag || !device || ![1, STEP, BIG_STEP].includes(step)) return;
    let next = shift(draft, device, v[0] * step, v[1] * step);
    // Menolak hanya bila gerakan MENAMBAH benturan; dokumen yang sudah bentrok boleh diperbaiki.
    const current = rectsNow();
    if (collisions(globalRects(next)) && !collisions(current)) {
      const { dx, dy } = snap(current, device, step, v);
      if (dx * v[0] + dy * v[1] <= 0) return say("This move would overlap monitors. Move canceled.", true);
      next = shift(draft, device, dx, dy);
    }
    setDraft(next, key);
    sayDraft();
  }

  // --- menempatkan perangkat/monitor dari baki ---
  function place(device, monitorId) {
    if (busy || drag) return;
    const id = deviceKey(device);
    const mons = (active.detected.find((d) => deviceKey(d.device) === id)?.monitors ?? [])
      .filter((m) => monitorId === undefined || m.id === monitorId)
      .map(({ id, x, y, w, h: mh }) => ({ id, x, y, w, h: mh }));
    if (!mons.length) return say(`No monitors detected on ${nameOf(id)}. Connect it, then place it.`, true);
    const next = clone(draft);
    const group = next.devices.find((d) => deviceKey(d.device) === id);
    if (group) group.monitors.push(...mons);
    else {
      const b = bounds(globalRects(next)); // taruh di kanan semua monitor: bebas benturan
      next.devices.push({
        device: id,
        x: (b ? b.x + b.w : 0) - Math.min(...mons.map((m) => m.x)),
        y: (b ? b.y : 0) - Math.min(...mons.map((m) => m.y)),
        monitors: mons,
      });
    }
    if (collisions(globalRects(next))) return say("Move another monitor first to make room.", true);
    if (monitorId === undefined) next.unplaced = next.unplaced.filter((d) => deviceKey(d) !== id);
    next.unplaced_monitors = next.unplaced_monitors.filter((m) => deviceKey(m.device) !== id || (monitorId !== undefined && m.id !== monitorId));
    say(`${monitorId === undefined ? "Device" : "Monitor"} placed. Select Apply to save.`);
    setDraft(next, `${group?.device ?? id}:${mons[0].id}`); // fokus ke kartu baru: langsung bisa digeser dengan panah
  }

  function autoArrange() {
    if (dead || busy || drag) return;
    const usable = (active.detected ?? []).filter((d) => Array.isArray(d.monitors) && d.monitors.length > 0);
    if (!usable.length) return say("No monitors detected to arrange.", true);
    const ordered = [...usable].sort((a, b) => {
      if (a.device === "self") return -1;
      if (b.device === "self") return 1;
      return String(a.device).localeCompare(String(b.device));
    });
    const next = emptyDoc();
    let cursorX = 0;
    let prevMidY = null;
    for (const d of ordered) {
      const mons = d.monitors
        .filter((m) => m && m.w > 0 && m.h > 0)
        .map(({ id, x, y, w, h: mh }) => ({ id, x, y, w, h: mh }));
      if (!mons.length) continue;
      const minX = Math.min(...mons.map((m) => m.x));
      const maxX = Math.max(...mons.map((m) => m.x + m.w));
      const minY = Math.min(...mons.map((m) => m.y));
      const maxY = Math.max(...mons.map((m) => m.y + m.h));
      const spanH = maxY - minY;
      const dx = cursorX - minX;
      const dy = prevMidY === null ? -minY : Math.round(prevMidY - spanH / 2) - minY;
      next.devices.push({ device: d.device, x: dx, y: dy, monitors: mons });
      cursorX += maxX - minX;
      prevMidY = dy + minY + spanH / 2;
    }
    if (!next.devices.length) return say("No monitors detected to arrange.", true);
    const placedSet = new Set(next.devices.map((d) => deviceKey(d.device)));
    const retained = draft.devices.filter((d) => !placedSet.has(deviceKey(d.device)));
    const local = next.devices.find((d) => deviceKey(d.device) === "self");
    const savedLocal = draft.devices.find((d) => deviceKey(d.device) === "self");
    if (local && savedLocal) {
      const dx = savedLocal.x - local.x;
      const dy = savedLocal.y - local.y;
      for (const d of next.devices) { d.x += dx; d.y += dy; }
    }
    const fixed = globalRects({ devices: retained });
    const moving = globalRects(next);
    if (moving.some((m) => fixed.some((f) => overlap(f, m)))) {
      // Ruang layar offline tetap dipesan. Geser seluruh kelompok aktif agar tepinya tetap tersambung.
      const reserved = bounds(fixed);
      const arranged = bounds(moving);
      const left = reserved.x - (arranged.x + arranged.w);
      const right = reserved.x + reserved.w - arranged.x;
      const dx = Math.abs(left) < right ? left : right;
      for (const d of next.devices) d.x += dx;
    }
    next.devices.push(...clone(retained));
    next.unplaced_monitors = draft.unplaced_monitors.filter((m) => !next.devices.some(
      (d) => deviceKey(d.device) === deviceKey(m.device) && d.monitors.some((placed) => placed.id === m.id),
    ));
    next.unplaced = [...new Set([...(active.doc.unplaced ?? []), ...(draft.unplaced ?? [])])]
      .filter((id) => !next.devices.some((d) => deviceKey(d.device) === deviceKey(id)));
    const first = next.devices[0];
    setDraft(next, `${first.device}:${first.monitors[0].id}`, draft, true);
    say(dirty() ? "Layout arranged. Select Apply to save it on this computer."
      : "The current layout already matches the detected monitors.");
  }

  // --- tombol ---
  bAuto.addEventListener("click", autoArrange);
  // Monitor geometry can be identical before and after a reconnect. A read
  // started on the old session must still yield to the new session's snapshot.
  function layoutStamp(layout, key = JSON.stringify(layout)) {
    const sessions = layout.detected?.map(d => peer(d.device)?.session);
    return { key, sessions: JSON.stringify(sessions) };
  }
  function guardLayoutReply() {
    const atSubmit = lastStateLayout;
    const connected = new Set(st?.peers?.filter(p => p.online).map(p => p.id));
    // A direct reply can catch either half of a brief disconnect between
    // identical snapshots. Keep the draft and the last reported routes until
    // the workspace confirms a change in which computers have screens.
    const visible = layout => new Set(layout.detected.filter(d => d.monitors.length).map(d => deviceKey(d.device)));
    return layout => {
      if (lastStateLayout !== atSubmit) return false;
      if (!layout?.detected) return true;
      const known = visible(incoming ?? active);
      const reported = visible(layout);
      for (const id of reported) if (!known.has(id) && isOffline(id)) return false;
      for (const id of known) {
        if (connected.has(id) && peer(id)?.online && !reported.has(id)) return false;
      }
      return true;
    };
  }

  // A read can catch a temporary scale or primary-display change that
  // never appears in the state stream. Verify it before dropping the draft.
  async function reloadDisplays() {
    const expected = incoming;
    const current = guardLayoutReply();
    const reading = displayRead = {};
    busy = true;
    bCancel.setAttribute("aria-busy", "true");
    say("Checking the latest displays…");
    render();
    let loadedLatest = false;
    try {
      const latest = await readLayout();
      if (dead) return;
      // A conflict read can see a temporary scale or primary display
      // change which never reached the event stream. A snapshot during
      // reload may then match the old event exactly and still be newer
      // than the read. Keep the draft if those two observations disagree.
      const reported = reading.layout;
      const disagrees = reported && (JSON.stringify(reported.detected) !== JSON.stringify(latest.detected) ||
        JSON.stringify(reported.doc) !== JSON.stringify(latest.doc));
      if (disagrees && expected === incoming && current(latest)) receive(reported);
      if (disagrees || expected !== incoming || !current(latest)) {
        say(incoming
          ? "The displays changed again. Your draft is preserved. Review the layout before reloading."
          : "The displays changed again. Your draft is preserved. Review it before applying.");
        return;
      }
      // This read becomes the comparison point. A subsequent return to the
      // previous scale or primary display is a new change, even on the same doc.
      lastStateLayout = layoutStamp(latest);
      load(latest);
      loadedLatest = true;
      say("Latest layout loaded.");
    } catch {
      if (!dead && expected === incoming) {
        // A temporary monitor change may only have appeared in the conflict
        // read. A full state report can restore the original screens even
        // when this read failed and the session did not change.
        if (reading.layout && current(reading.layout)) {
          receive(reading.layout);
          return;
        }
        if (lastStateLayout) lastStateLayout.recheck = true;
        say("Could not confirm the latest displays. Your draft is preserved. Select Reload latest layout to try again.", true);
      }
    } finally {
      displayRead = null;
      if (!dead) {
        busy = false;
        bCancel.removeAttribute("aria-busy");
        if (shown.pending) schedulePreview();
        render();
        if (loadedLatest) bAuto.focus?.();
      }
    }
  }

  // The write may have committed even if its receipt never arrives. Race
  // the receipt with a read or a state event, never with another write.
  async function checkSavedLayout(task) {
    if (dead || task !== layoutWrite || task.checking) return;
    task.delayed = task.checking = true;
    const current = guardLayoutReply();
    say("Saving is taking longer. Checking the saved layout…");
    render();
    const saved = await readLayout().catch(() => null);
    if (dead || layoutWrite !== task) return;
    const latest = saved && current(saved) ? saved : incoming;
    const { base, base_detected, doc } = task.payload;
    if (latest && canon(latest.doc) === canon(doc)) return task.finish(latest);
    if (latest && (JSON.stringify(latest.doc) !== JSON.stringify(base) ||
        (base_detected && JSON.stringify(latest.detected) !== JSON.stringify(base_detected)))) {
      if (latest === saved) receive(latest);
      return task.finish(keepDraft);
    }
    task.checking = false;
    say("Could not confirm the save. Your draft is preserved. Check again or keep editing.", true);
    render();
  }

  async function submitLayout(payload) {
    const task = layoutWrite = { payload };
    const checked = new Promise(resolve => { task.finish = resolve; });
    task.timer = setTimeout(() => void checkSavedLayout(task), 5000);
    task.timer.unref?.();
    try {
      const reply = await Promise.race([ctx.ipc.invoke("layout_apply", payload), checked]);
      // An incomplete reply can cross the automatic check. Keep that read
      // and its controls alive instead of starting a second verification.
      if (task.checking && reply !== keepDraft &&
          (!validLayout(reply, deviceKey, payload.base_detected) || canon(reply.doc) !== canon(payload.doc))) {
        return await checked;
      }
      return reply;
    } finally {
      clearTimeout(task.timer);
      layoutWrite = null;
    }
  }

  async function apply(base, detected, replacing = false) {
    if (dead || busy || (incoming && !replacing)) return;
    if (drag || collisions(rectsNow())) return say("Finish moving the monitor without overlaps before applying changes.", true);
    if (!incoming && !dirty()) return say("No changes to apply.");
    busy = true;
    const pending = replacing ? bOverride : bApply;
    pending.setAttribute("aria-busy", "true");
    const currentReply = guardLayoutReply();
    invalidatePreviews();
    render();
    try {
      if (replacing) {
        const latest = await readLayout();
        if (dead) return;
        const current = currentReply(latest);
        if (!current || JSON.stringify(latest.doc) !== JSON.stringify(base) || JSON.stringify(latest.detected) !== JSON.stringify(detected)) {
          if (current) receive(latest);
          say("The layout changed again. Review it before confirming replacement.");
          return;
        }
        if (displaysChanged(latest)) {
          incoming = latest;
          say("The monitors changed. Reload the latest layout before editing these displays.");
          return;
        }
      }
      const res = await submitLayout({ base: clone(base), base_detected: detected ? clone(detected) : null, doc: clone(draft) });
      if (dead) return;
      if (res === keepDraft) {
        say("Your draft is preserved. The earlier save may still finish. Review the layout before applying again.");
        return;
      }
      // The engine adds revision metadata but preserves the submitted geometry.
      // A well-formed receipt for a different document cannot confirm this save.
      if (preserveMonitorChange(incoming)) return;
      if (validLayout(res, deviceKey, detected) && canon(res.doc) === canon(draft)) {
        const latest = currentReply(res)
          ? { ...res, detected: res.detected ?? detected }
          : incoming ?? active;
        if (canon(latest.doc) !== canon(draft)) {
          say("Your changes were saved, but a newer layout arrived. Your draft is preserved. Review the latest layout.");
          return;
        }
        if (preserveMonitorChange(latest)) return;
        load(latest);
      } else {
        // The write might have succeeded. Check once without repeating it or
        // letting a late read overwrite a newer event from another computer.
        const saved = await readLayout().catch(() => null);
        if (dead) return;
        const current = currentReply(saved);
        const latest = current ? saved : incoming ?? active;
        if (preserveMonitorChange(incoming) || preserveMonitorChange(latest)) return;
        if (!latest || canon(latest.doc) !== canon(draft)) {
          if (saved && current) receive(saved);
          return fail(new Error("Could not confirm the saved layout. Your draft is still here."));
        }
        load(latest);
      }
      if (ctx.toast) {
        say("");
        ctx.toast("Layout applied on this computer.");
      } else say("Layout applied on this computer.");
    } catch (e) {
      fail(e);
      if (e?.code === "layout_conflict") {
        try {
          const latest = await readLayout();
          if (!dead && currentReply(latest)) receive(latest);
        } catch (readError) { fail(readError); }
      }
    } finally {
      if (!dead) {
        busy = false;
        pending.removeAttribute("aria-busy");
        bApply.removeAttribute("aria-busy");
        if (shown.pending) schedulePreview();
        render();
      }
    }
  }
  bApply.addEventListener("click", event => {
    if (dead || event.detail > 1) return;
    if (layoutWrite?.delayed) return void checkSavedLayout(layoutWrite);
    void apply(active.doc, baseDetected);
  });
  bOverride.addEventListener("click", event => {
    // A double click is a single choice. A fresh pointer click has detail 1,
    // while keyboard and assistive technology activations normally use 0.
    if (event.detail > 1 || dead || busy || drag || !incoming || displaysChanged(incoming)) return;
    if (confirmBase !== incoming) {
      confirmBase = incoming;
      say("Replace the latest saved layout with this draft? Select Confirm replacement to apply.");
      render();
      return;
    }
    confirmBase = null;
    void apply(incoming.doc, incoming.detected, true);
  });
  bCancel.addEventListener("click", event => {
    if (dead || event.detail > 1) return;
    if (layoutWrite?.delayed) return layoutWrite.finish(keepDraft);
    if (busy) return;
    if (incoming) {
      if (drag) finishDrag(true);
      if (displaysChanged(incoming) && lastStateLayout?.key !== JSON.stringify(incoming)) {
        void reloadDisplays();
        return;
      }
      load(incoming);
      say("Latest layout loaded.");
      bAuto.focus?.();
      return;
    }
    if (!drag && !dirty()) return;
    if (drag) finishDrag(true);
    clearHistory();
    draft = clone(active.doc);
    shown = { routes: active.routes, conflicts: active.conflicts };
    invalidatePreviews();
    render();
    say("Changes canceled.");
  });
  bIdentify.addEventListener("click", async () => {
    if (dead || bIdentify.hasAttribute("aria-busy")) return;
    bIdentify.setAttribute("aria-busy", "true");
    bIdentify.setAttribute("aria-disabled", "true");
    const prior = status.textContent;
    const task = numbering = {};
    const finish = () => {
      if (dead || numbering !== task) return false;
      clearTimeout(task.timer);
      numbering = null;
      bIdentify.removeAttribute("aria-busy");
      bIdentify.removeAttribute("aria-disabled");
      return prior === status.textContent;
    };
    task.timer = setTimeout(() => {
      if (finish()) say("Could not confirm the monitor numbers. Try Show monitor numbers again.", true);
    }, 8000);
    task.timer.unref?.();
    try {
      const r = await ctx.ipc.invoke("identify_monitors");
      if (finish()) say(r?.count ? `Numbers shown on ${r.count} monitor${r.count === 1 ? "" : "s"}.` : "No monitors available to number.");
    } catch (e) {
      if (finish()) fail(e);
    }
  });

  render();
  const resize = globalThis.ResizeObserver && new ResizeObserver(() => {
    if (!dead && map.clientWidth && !drag) render();
  });
  resize?.observe(map);
  async function loadInitial() {
    if (dead || loaded || bLoad.hasAttribute("aria-busy")) return;
    bLoad.setAttribute("aria-busy", "true");
    bLoad.setAttribute("aria-disabled", "true");
    say("Loading layout…");
    try {
      const l = await readLayout();
      if (dead) return;
      if (!lastStateLayout) return receive(l);
      // A first snapshot can arrive before the initial monitor list. Use
      // the same list for placement and for the save precondition. Never
      // revive displays already disconnected by a subsequent snapshot.
      if (!busy && !incoming && !lastSig.size && !active.detected.length && l.detected.length &&
          JSON.stringify(l.doc) === JSON.stringify(active.doc)) {
        setActive({ ...active, detected: l.detected });
        baseDetected = clone(l.detected);
        lastStateLayout = layoutStamp(l);
        render();
      }
    } catch (e) {
      // A full snapshot may already have supplied the missing layout.
      if (dead || loaded) return;
      bLoad.hidden = false;
      say(e?.message || "Could not load the displays. Try again.", true);
    } finally {
      bLoad.removeAttribute("aria-busy");
      bLoad.removeAttribute("aria-disabled");
    }
  }
  bLoad.addEventListener("click", loadInitial);
  void loadInitial();

  return {
    restartBlock: () => busy ? "Wait for the layout to finish saving."
      : drag || dirty() ? "Apply or cancel your layout changes before restarting." : null,
    showDevice(id) {
      const target = deviceKey(id);
      for (const { card } of cardNodes.values()) {
        const device = card.getAttribute("data-device");
        if (deviceKey(device) !== target) continue;
        selectGroup(device);
        if (target !== "self" && !position.hidden) {
          return positions.find(p => p.b.getAttribute("aria-pressed") === "true")?.b ??
            positions.find(p => p.b.getAttribute("aria-disabled") !== "true")?.b ?? card;
        }
        return card;
      }
      return trayBtns[`d:${target}`] ?? Object.entries(trayBtns).find(([key]) => key.startsWith(`m:${target}:`))?.[1] ?? null;
    },
    update(state) {
      if (dead) return;
      st = state ?? st;
      // Transfer progress, pairing countdowns, etc. must not rebuild the map.
      const signature = JSON.stringify([
        st?.me?.id, st?.me?.name, st?.me?.controller, st?.controlled_by, st?.session_blocked, st?.shared_controllers, st?.pointer_on,
        st?.settings?.shared_pointer, st?.focus,
        st?.peers?.map(p => [p.id, p.name, p.online, p.connecting, p.pending_pair, p.monitors?.map(m => m.id)]), st?.roster?.map(p => [p.id, p.name]),
      ]);
      const changed = signature !== lastPresentation;
      lastPresentation = signature;
      const key = state?.layout ? JSON.stringify(state.layout) : null;
      if (key && (key === lastStateLayout?.key || validLayout(state.layout, deviceKey))) {
        if (displayRead) displayRead.layout = state.layout;
        const stamp = layoutStamp(state.layout, key);
        if (key !== lastStateLayout?.key || stamp.sessions !== lastStateLayout.sessions || lastStateLayout.recheck) {
          lastStateLayout = stamp;
          return receive(state.layout);
        }
      }
      if (changed) render();
    },
    unmount() {
      dead = true;
      clearTimeout(numbering?.timer);
      layoutWrite?.finish(keepDraft);
      invalidatePreviews();
      clearHistory();
      cardNodes.clear();
      resize?.disconnect();
      previews.stop();
      dom.removeEventListener("keydown", onKey);
      root.replaceChildren();
    },
  };
}
