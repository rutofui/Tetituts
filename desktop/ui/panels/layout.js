import { bounds, collisions, fitView, globalRects, overlap, snap, toLogical, toView } from "../lib/geometry.js";

const PREVIEW_DELAY_MS = 100;
const SNAP_VIEW_PX = 10; // ambang snap dalam piksel peta; dibagi skala jadi satuan logis
const STEP = 10; // panah: 10 piksel logis
const BIG_STEP = 100; // Shift+panah
const KEYS = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] };
const SIDE = { left: "kiri", right: "kanan", top: "atas", bottom: "bawah" };
const clone = (v) => JSON.parse(JSON.stringify(v));
const emptyDoc = () => ({ version: 2, devices: [], unplaced: [], unplaced_monitors: [] });
const short = (id) => (id === "self" ? "Komputer ini" : String(id).slice(0, 8));

export function mount(root, ctx) {
  const dom = root.ownerDocument;
  const h = (tag, attrs = {}, ...kids) => {
    const e = dom.createElement(tag);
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
  let st = ctx.state?.get?.() ?? null; // AppState terakhir (nama, daring, pengendali)
  let drag = null;
  let busy = false;
  let dead = false;
  let req = 0;
  let timer = null;
  let lastStateLayout = null;
  let view = { scale: 1, ox: 0, oy: 0, bx: 0, by: 0 };
  let cardNodes = new Map();
  let trayBtns = {}; // kunci baris baki -> tombol Tempatkan (untuk memulihkan fokus)
  let loaded = false;

  const status = h("p", { role: "status", "aria-live": "polite", "data-status": true, text: "Memuat tata letak…" });
  const syncBadge = h("p", { class: "layout-sync-status", "data-sync-status": true, hidden: true });
  const btn = (action, text) => h("button", { type: "button", "data-action": action, text });
  const bApply = btn("apply", "Terapkan");
  const bCancel = btn("cancel", "Batal");
  const bAuto = btn("auto-arrange", "Susun otomatis");
  const bIdentify = btn("identify", "Tampilkan nomor monitor");
  const monitors = h("div", { class: "layout-monitors" });
  const overlay = h("div", { class: "layout-routes", "aria-hidden": "true" });
  const emptyMap = h("p", { class: "layout-empty", text: "Belum ada monitor dalam tata letak." });
  const noRoute = h("p", { class: "layout-route-warning", "data-no-route": true, role: "status", hidden: true });
  const map = h("div", { class: "layout-map", "data-map": true, role: "group", "aria-label": "Peta tata letak monitor" }, emptyMap, monitors, overlay);
  const devList = h("ul", { "data-devices": true, "aria-label": "Perangkat" });
  const routeList = h("ul", { "data-route-list": true, "aria-label": "Rute aktif" });
  const conflictList = h("ul", { "data-conflicts": true, "aria-label": "Konflik" });
  const tray = h("ul", { "data-unplaced": true });
  const unplaced = h("section", {}, h("h3", { text: "Belum ditempatkan" }), tray);
  const routesHeading = h("h3", { text: "Tepi yang bisa dilewati kursor" });
  const details = h("details", { class: "layout-details" }, h("summary", { text: "Rincian tata letak" }), devList, routesHeading, routeList);
  const hint = h("p", { class: "layout-hint", text: "Seret layar hingga tepinya bertemu. Gunakan panah untuk menggeser 10 piksel, Alt + panah untuk 1 piksel, atau Shift + panah untuk 100 piksel." });
  const header = h("div", { class: "layout-head" }, h("h2", { text: "Tata letak monitor" }), syncBadge);
  const toolbar = h("div", { class: "layout-toolbar" }, bIdentify, bAuto, status, bCancel, bApply);
  const footer = h("div", { class: "layout-footer" }, noRoute, conflictList, unplaced, details);
  root.replaceChildren(header, hint, map, toolbar, footer);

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
  const nameOf = (id) => (id === "self" ? st?.me?.name ?? short(id) : peer(id)?.name ?? short(id));
  const isController = (id) => (id === "self" ? !!st?.me?.controller : st?.controlled_by?.peer === id);
  const isOffline = (id) => id !== "self" && peer(id)?.online === false;
  const deviceKey = (id) => id === st?.me?.id ? "self" : id;
  let screenNumbers = new Map();
  const screenLabel = (device, id) => `Monitor ${screenNumbers.get(`${deviceKey(device)}:${id}`) ?? id}`;
  const monName = ([device, id]) => `${screenLabel(device, id)} (${nameOf(device)})`;

  const rectsNow = () => globalRects(draft);
  function computeView(rects) {
    const b = bounds(rects);
    const wide = b ? { x: b.x - b.w / 4, y: b.y - b.h / 4, w: b.w * 1.5, h: b.h * 1.5 } : [];
    return fitView(wide, { w: map.clientWidth || 800, h: map.clientHeight || 420 }, 8);
  }

  const conflictText = (c) => {
    switch (c.type) {
      case "monitor_unplaced": return `Tempatkan ${monName(c.monitor)} agar kursor bisa berpindah ke sana.`;
      case "monitor_resized": return `Ukuran ${monName(c.monitor)} berubah dari ${c.was?.join("×")} menjadi ${c.now?.join("×")}. Periksa posisinya.`;
      case "duplicate_device": return `Perangkat ${nameOf(c.device)} muncul lebih dari sekali.`;
      case "duplicate_monitor": return `${monName(c.monitor)} muncul lebih dari sekali.`;
      case "device_unplaced": return `Perangkat ${nameOf(c.device)} belum ditempatkan.`;
      case "invalid_rect": return `Ukuran ${monName(c.monitor)} tidak sah.`;
      case "overlap": return `${monName(c.a)} dan ${monName(c.b)} tumpang tindih.`;
      default: return "Susunan monitor perlu diperiksa.";
    }
  };

  function render(focusKey) {
    if (dead) return;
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
    screenNumbers = new Map();
    for (const { device, monitors } of active.detected) {
      const id = deviceKey(device);
      for (const monitor of monitors) screenNumbers.set(`${id}:${monitor.id}`, screenNumbers.size + 1);
      if (monitors.length && !listedDevices.has(id)) unplacedDevices.add(id);
    }
    hint.hidden = !rects.length;
    emptyMap.hidden = !loaded || rects.length > 0;
    unplaced.hidden = !unplacedDevices.size && !draft.unplaced_monitors.length;
    details.hidden = !draft.devices.length && !shown.routes.length;
    routesHeading.hidden = !shown.routes.length;
    const online = active.detected.filter((d) => d.monitors.length && !isOffline(d.device) && placedDevices.has(deviceKey(d.device)));
    const reachable = new Set(["self"]);
    if (loaded && !drag && !shown.pending && online.some((d) => deviceKey(d.device) === "self")) {
      let count;
      do {
        count = reachable.size;
        for (const route of shown.routes) {
          if (reachable.has(deviceKey(route.from[0]))) reachable.add(deviceKey(route.to[0]));
        }
      } while (count !== reachable.size);
      const missing = online.filter((d) => !reachable.has(deviceKey(d.device)));
      noRoute.hidden = missing.length === 0;
      const warning = missing.length ? `Kursor belum dapat mencapai ${missing.map((d) => nameOf(d.device)).join(", ")} dari komputer ini. Rapatkan tepi layar agar kursor dapat menyeberang.` : "";
      if (noRoute.textContent !== warning) noRoute.textContent = warning;
    } else noRoute.hidden = true;
    view = drag ? drag.view : computeView(rects);
    const hit = collisions(rects);
    const cards = {};
    const nextNodes = new Map();
    const nextCards = [];
    for (const r of rects) {
      const key = `${r.device}:${r.id}`;
      const v = toView(r, view);
      const offline = isOffline(r.device);
      const controller = isController(r.device);
      const colliding = hit && rects.some((o) => o.device !== r.device && overlap(o, r));
      const dragging = drag?.device === r.device;
      const dName = nameOf(r.device);
      let entry = cardNodes.get(key);
      if (!entry) {
        const card = h("button", { type: "button", tabindex: "0", "data-device": r.device, "data-monitor": r.id });
        const title = h("strong");
        const sub = h("small", { text: dName });
        const bCtrl = h("span", { "data-badge": "pengendali", text: "Pengendali" });
        const bOff = h("span", { "data-badge": "offline", text: "Offline" });
        const bCol = h("span", { "data-badge": "bentrok", text: "Bentrok" });
        card.addEventListener("pointerdown", (ev) => startDrag(ev, r.device, r.id));
        card.addEventListener("keydown", (ev) => nudge(ev, r.device, key));
        entry = { card, title, sub, bCtrl, bOff, bCol, sig: "" };
      }
      const cls = `layout-card${offline ? " offline" : ""}${colliding ? " collision" : ""}${dragging ? " dragging" : ""}`;
      if (entry.card.getAttribute("class") !== cls) entry.card.setAttribute("class", cls);
      const label = screenLabel(r.device, r.id);
      if (entry.title.textContent !== label) entry.title.textContent = label;
      if (entry.sub.textContent !== dName) entry.sub.textContent = dName;
      entry.card.setAttribute("data-x", String(r.x));
      entry.card.setAttribute("data-y", String(r.y));
      entry.card.setAttribute("data-w", String(r.w));
      entry.card.setAttribute("data-h", String(r.h));
      entry.card.setAttribute("aria-label", `${label}, ${dName}${controller ? ", pengendali" : ""}${offline ? ", offline" : ""}${colliding ? ", bentrok" : ""}. Panah menggeser perangkat ${STEP} piksel, Alt dan panah 1 piksel, Shift dan panah ${BIG_STEP} piksel.`);
      const bSig = `${controller ? 1 : 0}${offline ? 1 : 0}${colliding ? 1 : 0}`;
      if (entry.sig !== bSig) {
        entry.sig = bSig;
        const kids = [entry.title, entry.sub];
        if (controller) kids.push(entry.bCtrl);
        if (offline) kids.push(entry.bOff);
        if (colliding) kids.push(entry.bCol);
        entry.card.replaceChildren(...kids);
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
    cards[focusKey]?.focus?.();

    devList.replaceChildren(
      ...draft.devices.map((d) =>
        h("li", { "data-device-row": d.device },
          h("strong", { text: nameOf(d.device) }),
          h("span", { text: ` · ${d.monitors.length} monitor` }),
          ...(isController(d.device) ? [h("span", { "data-badge": "pengendali", text: " · Pengendali" })] : []),
          ...(isOffline(d.device) ? [h("span", { "data-badge": "offline", text: " · Offline" })] : []),
        )),
    );

    overlay.replaceChildren(...shown.routes.map((rt) => routeBar(rt, rects)));
    routeList.replaceChildren(
      ...shown.routes.map((rt) => h("li", { text: `${monName(rt.from)} → ${monName(rt.to)}, sisi ${SIDE[rt.side] ?? rt.side}` })),
    );
    conflictList.replaceChildren(...shown.conflicts.map((c) => h("li", { "data-conflict": c.type, text: conflictText(c) })));

    trayBtns = {};
    tray.replaceChildren(
      ...Array.from(unplacedDevices, (id) => trayRow(`d:${id}`, { "data-unplaced-device": id }, `Perangkat ${nameOf(id)}`, () => place(id))),
      ...draft.unplaced_monitors.map((m) =>
        trayRow(`m:${m.device}:${m.id}`, { "data-unplaced-monitor": `${m.device}:${m.id}` }, monName([m.device, m.id]), () => place(m.device, m.id))),
    );
    // Baris yang terfokus hilang: jatuh ke tombol baki pertama, atau Terapkan bila baki kosong.
    if (trayKey !== null) (trayBtns[trayKey] ?? Object.values(trayBtns)[0] ?? bApply).focus?.();
    const syncMeta = dirty() ? null : active.doc?.sync;
    if (syncMeta && typeof syncMeta === "object") {
      syncBadge.textContent = syncMeta.auto
        ? "Tersusun dan tersinkron otomatis ke perangkat terhubung"
        : "Tersinkron ke perangkat terhubung";
      syncBadge.hidden = false;
    } else if (loaded && dirty()) {
      syncBadge.textContent = "Draf lokal — pilih Terapkan untuk menyinkronkan.";
      syncBadge.hidden = false;
    } else {
      syncBadge.textContent = "";
      syncBadge.hidden = true;
    }
    const canAutoArrange = !busy && (active.detected ?? []).some((d) => Array.isArray(d.monitors) && d.monitors.length > 0);
    bAuto.setAttribute("aria-disabled", canAutoArrange ? "false" : "true");
    // aria-disabled, bukan disabled: tombol terfokus yang di-disable menjatuhkan fokus ke body. Klik saat
    // busy ditolak oleh guard di handler.
    // Tanpa perubahan, Terapkan dan Batal tidak melakukan apa pun: tampilkan nonaktif.
    const idle = busy || !dirty();
    for (const b of [bApply, bCancel]) b.setAttribute("aria-disabled", idle ? "true" : "false");
  }

  function trayRow(key, attrs, label, onPlace) {
    const b = h("button", { type: "button", text: "Tempatkan", disabled: busy });
    b.addEventListener("click", onPlace);
    trayBtns[key] = b;
    return h("li", attrs, h("span", { text: label }), b);
  }

  // Sorotan = segmen dari backend; panel hanya memosisikan berdasarkan koordinat start/end global.
  function routeBar(rt, rects) {
    const bar = h("div", {
      class: "layout-route",
      "data-route": true,
      "data-from-device": rt.from[0], "data-from-monitor": rt.from[1],
      "data-to-device": rt.to[0], "data-to-monitor": rt.to[1],
      "data-side": rt.side, "data-start": rt.start, "data-end": rt.end,
    });
    const r = rects.find((m) => m.device === rt.from[0] && m.id === rt.from[1]);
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

  function schedulePreview() {
    clearTimeout(timer);
    shown = { routes: [], conflicts: [], pending: true };
    timer = setTimeout(() => {
      timer = null;
      if (dead) return;
      const r = ++req;
      ctx.ipc.invoke("layout_preview", { req: r, doc: clone(draft) }).catch(fail);
    }, PREVIEW_DELAY_MS);
  }
  function setDraft(next, focusKey) {
    draft = next;
    schedulePreview();
    render(focusKey);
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
  const sayDraft = () => say(dirty() ? "Perubahan belum disimpan." : "Kembali ke susunan tersimpan.");
  // Buang semua jawaban pratinjau yang masih beredar.
  const invalidatePreviews = () => { clearTimeout(timer); timer = null; req++; };

  const stopPreview = ctx.ipc.listen(ctx.ipc.EVENTS.layout_preview, (ev) => {
    if (dead || !ev || ev.req !== req || timer || drag) return; // hanya req terbaru
    shown = { routes: ev.routes ?? [], conflicts: ev.conflicts ?? [] };
    render();
  });

  // Susunan aktif selalu mengikuti backend; draf pengguna hanya diganti lewat load().
  function setActive(l) {
    active = { doc: l.doc ?? emptyDoc(), detected: l.detected ?? active.detected, routes: l.routes ?? [], conflicts: l.conflicts ?? [] };
  }
  function load(l) {
    if (dead) return;
    loaded = true;
    if (status.textContent === "Memuat tata letak…") say("");
    setActive(l);
    draft = clone(active.doc);
    shown = { routes: active.routes, conflicts: active.conflicts };
    invalidatePreviews();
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
    map.setPointerCapture?.(ev.pointerId);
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
      say("Monitor bertumpuk. Lepaskan untuk kembali ke posisi sebelumnya.", true);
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
      render(focusTarget);
      return;
    }
    if (cancel) {
      draft = start;
      invalidatePreviews();
      shown = dirty() ? startShown : { routes: active.routes, conflicts: active.conflicts };
      render(focusTarget);
      say("Gerakan dibatalkan.");
      return;
    }
    setDraft(valid, focusTarget);
    if (invalid) say("Monitor bertumpuk. Posisi sebelumnya dipulihkan.", true);
    else sayDraft();
  }
  for (const [type, cancel] of [["pointerup", false], ["pointercancel", true], ["lostpointercapture", true]]) {
    map.addEventListener(type, (ev) => { if (drag && ev.pointerId === drag.pointerId) finishDrag(cancel); });
  }
  const onKey = (ev) => {
    if (ev.key === "Escape" && drag) { ev.preventDefault?.(); finishDrag(true); }
  };
  dom.addEventListener("keydown", onKey);

  function nudge(ev, device, key) {
    const v = KEYS[ev.key];
    if (!v || busy || drag) return;
    ev.preventDefault?.();
    const step = ev.altKey ? 1 : ev.shiftKey ? BIG_STEP : STEP;
    let next = shift(draft, device, v[0] * step, v[1] * step);
    // Menolak hanya bila gerakan MENAMBAH benturan; dokumen yang sudah bentrok boleh diperbaiki.
    const current = rectsNow();
    if (collisions(globalRects(next)) && !collisions(current)) {
      const { dx, dy } = snap(current, device, step, v);
      if (dx * v[0] + dy * v[1] <= 0) return say("Monitor akan bertumpuk. Gerakan dibatalkan.", true);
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
    if (!mons.length) return say("Monitor perangkat itu belum terdeteksi.", true);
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
    if (collisions(globalRects(next))) return say("Geser monitor lain lebih dulu agar ada ruang.", true);
    if (monitorId === undefined) next.unplaced = next.unplaced.filter((d) => deviceKey(d) !== id);
    next.unplaced_monitors = next.unplaced_monitors.filter((m) => deviceKey(m.device) !== id || (monitorId !== undefined && m.id !== monitorId));
    say(`${monitorId === undefined ? "Perangkat" : "Monitor"} ditempatkan. Pilih Terapkan untuk menyimpan.`);
    setDraft(next, `${group?.device ?? id}:${mons[0].id}`); // fokus ke kartu baru: langsung bisa digeser dengan panah
  }

  function autoArrange() {
    if (busy || drag) return;
    const usable = (active.detected ?? []).filter((d) => Array.isArray(d.monitors) && d.monitors.length > 0);
    if (!usable.length) return say("Belum ada monitor terdeteksi untuk disusun.", true);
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
    if (!next.devices.length) return say("Belum ada monitor terdeteksi untuk disusun.", true);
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
    draft = next;
    clearTimeout(timer);
    timer = null;
    shown = { routes: [], conflicts: [], pending: true };
    const r = ++req;
    const first = next.devices[0];
    render(`${first.device}:${first.monitors[0].id}`);
    say(dirty() ? "Susunan otomatis dibuat. Pilih Terapkan untuk menyinkronkan ke semua perangkat."
      : "Susunan sudah sesuai dengan monitor yang terdeteksi.");
    ctx.ipc.invoke("layout_preview", { req: r, doc: clone(draft) }).catch(fail);
  }

  // --- tombol ---
  bAuto.addEventListener("click", autoArrange);
  bApply.addEventListener("click", async () => {
    if (dead || busy) return;
    if (drag || collisions(rectsNow())) return say("Selesaikan gerakan tanpa benturan sebelum menerapkan.", true);
    if (!dirty()) return say("Belum ada perubahan untuk diterapkan.");
    busy = true;
    invalidatePreviews();
    render();
    try {
      const res = await ctx.ipc.invoke("layout_apply", { doc: clone(draft) });
      if (dead) return;
      load(res); // backend memvalidasi ulang
      say("Tata letak diterapkan.");
    } catch (e) {
      fail(e);
    } finally {
      if (!dead) {
        busy = false;
        render();
      }
    }
  });
  bCancel.addEventListener("click", () => {
    if (dead || busy) return;
    if (!drag && !dirty()) return;
    if (drag) finishDrag(true);
    draft = clone(active.doc);
    shown = { routes: active.routes, conflicts: active.conflicts };
    invalidatePreviews();
    render();
    say("Perubahan dibatalkan.");
  });
  bIdentify.addEventListener("click", async () => {
    if (dead) return;
    try {
      const r = await ctx.ipc.invoke("identify_monitors");
      if (dead) return;
      say(r?.count ? `Nomor ditampilkan pada ${r.count} monitor.` : "Tidak ada monitor yang bisa diberi nomor.");
    } catch (e) {
      fail(e);
    }
  });

  render();
  const resize = globalThis.ResizeObserver && new ResizeObserver(() => {
    if (!dead && map.clientWidth && !drag) render();
  });
  resize?.observe(map);
  ctx.ipc.invoke("layout_get").then((l) => {
    if (dead) return;
    if (!drag && !dirty()) return load(l);
    setActive(l);
    render();
  }, fail);

  return {
    update(state) {
      if (dead) return;
      st = state ?? st;
      const key = state?.layout ? JSON.stringify(state.layout) : null;
      if (key && key !== lastStateLayout) {
        lastStateLayout = key;
        if (!drag && !busy && !timer && !dirty()) return load(state.layout);
        setActive(state.layout);
      }
      render();
    },
    unmount() {
      dead = true;
      clearTimeout(timer);
      timer = null;
      cardNodes.clear();
      resize?.disconnect();
      stopPreview();
      dom.removeEventListener("keydown", onKey);
      root.replaceChildren();
    },
  };
}
