// Tes panel layout: segmen digambar hanya dari backend, untuk setiap fixtures/layout/*.json.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath, pathToFileURL } from "node:url";
import { UI_DIR, Element, createDocument, readRawFixtures, setupFake, mountPanel, lib } from "./harness.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const FX = path.resolve(here, "../../fixtures/layout");
const clone = (v) => JSON.parse(JSON.stringify(v));
const tick = (ms = 0) => new Promise((r) => setTimeout(r, ms));
const DEBOUNCE = 140; // > tunda 100 ms panel
const fixtures = fs.readdirSync(FX).filter((f) => f.endsWith(".json")).sort()
  .map((f) => JSON.parse(fs.readFileSync(path.join(FX, f), "utf8")));

/** Peta detected fixture {id: monitors} -> bentuk IPC [{device, monitors}]. */
const toDetected = (fx) => Object.entries(fx.detected).map(([id, monitors]) => ({ device: id === fx.self_id ? "self" : id, monitors }));
/** AppState dengan peers dari fixture (online dari fx.online). */
function toState(fx, overrides = {}) {
  const raw = readRawFixtures().state;
  const ids = new Set([...Object.keys(fx.detected), ...fx.doc.devices.map((d) => d.device), ...fx.doc.unplaced]);
  ids.delete(fx.self_id); ids.delete("self");
  const tpl = raw.peers[0];
  const st = clone(raw);
  delete st.layout; // jangan biarkan layout bawaan fixture state mengisi gambar
  st.peers = [...ids].map((id) => ({ ...clone(tpl), id, name: `PC-${id.slice(0, 4)}`, online: fx.online.includes(id) }));
  return Object.assign(st, overrides);
}

/** Pasang panel dengan backend palsu; layout_preview menjawab lewat event bila `answer` diberikan. */
async function boot({ reply, state = null, answer = null, apply = null, handlers: extra = {}, registration = null }) {
  const env = await setupFake();
  const { ipc } = env;
  const previews = [], applies = [];
  const handlers = {
    ...env.fake.handlers,
    layout_get: () => clone(reply),
    layout_apply: (a) => { applies.push(clone(a)); return clone({ doc: a.doc, routes: [], conflicts: [], ...apply }); },
    layout_preview: (a) => {
      previews.push(clone(a));
      if (answer) queueMicrotask(() => ipc.emit(ipc.EVENTS.layout_preview, { type: "layout_preview", req: a.req, ...answer(a) }));
    },
    identify_monitors: () => ({ count: 3 }),
    ...extra,
  };
  ipc.useFake({ state: env.raw.state, handlers });
  const doc = createDocument(["layout"]);
  const root = doc.querySelector('[data-panel="layout"]');
  const notes = [];
  const ctx = { ipc, state: env.state, on_file_drop() { return () => {}; }, notify: (t) => notes.push(t) };
  if (registration) ctx.ipc = { ...ipc, listen(event, handler, required) {
    const stop = ipc.listen(event, handler, required);
    if (event === ipc.EVENTS.layout_preview) stop.ready = registration();
    return stop;
  } };
  const mod = await import(pathToFileURL(path.join(UI_DIR, "panels", "layout.js")).href);
  const panel = mod.mount(root, ctx);
  await tick();
  if (state) panel.update(state);
  return { ipc, root, doc, panel, previews, applies, notes, ctx };
}

const cards = (root) => root.querySelectorAll("[data-device]");
const card = (root, dev, mon) => cards(root).find((c) => c.getAttribute("data-device") === dev && c.getAttribute("data-monitor") === mon);
const drawn = (root) => root.querySelectorAll("[data-route]").map((e) => ({
  from: [e.getAttribute("data-from-device"), e.getAttribute("data-from-monitor")],
  to: [e.getAttribute("data-to-device"), e.getAttribute("data-to-monitor")],
  side: e.getAttribute("data-side"),
  start: Number(e.getAttribute("data-start")),
  end: Number(e.getAttribute("data-end")),
}));
const conflictsShown = (root) => root.querySelectorAll("[data-conflict]");
const key = (el, k, extra = {}) => el.dispatch("keydown", { key: k, preventDefault() {}, ...extra });
const statusText = (root) => root.querySelector("[data-status]").textContent;
// The heading badge is the only place that reports an unsaved draft.
const draftText = (root) => root.querySelector("[data-sync-status]").textContent;
const button = (root, action) => root.querySelector(`[data-action="${action}"]`);

for (const fx of fixtures) {
  test(`segmen digambar = expect.routes dari backend: ${fx.name}`, async () => {
    const { geometry } = { geometry: await lib("geometry") };
    const reply = { doc: fx.doc, detected: toDetected(fx), routes: [], conflicts: [] };
    const m = await boot({ reply, state: toState(fx), answer: () => ({ routes: fx.expect.routes, conflicts: fx.expect.conflicts }) });
    assert.deepEqual(drawn(m.root), [], "tanpa jawaban backend tidak ada segmen");
    // Ubah draf bolak-balik (netto nol) agar panel memanggil layout_preview.
    const rects = geometry.globalRects(fx.doc);
    const first = cards(m.root)[0];
    const dev = first.getAttribute("data-device");
    const dirs = [["ArrowUp", "ArrowDown", 0, -10], ["ArrowDown", "ArrowUp", 0, 10], ["ArrowLeft", "ArrowRight", -10, 0], ["ArrowRight", "ArrowLeft", 10, 0]];
    const [go, back] = dirs.find(([, , dx, dy]) => {
      const next = geometry.moveDevice(rects, dev, dx, dy);
      return !geometry.collisions(next) || geometry.collisions(rects);
    });
    key(first, go);
    key(cards(m.root).find((c) => c.getAttribute("data-device") === dev), back);
    await tick(DEBOUNCE);
    assert.equal(m.previews.length, 1, "satu pratinjau setelah ditunda");
    assert.ok(m.previews[0].req >= 1);
    assert.deepEqual(m.previews[0].doc, fx.doc);
    await tick();
    assert.deepEqual(drawn(m.root), fx.expect.routes);
    assert.deepEqual(conflictsShown(m.root).map((e) => e.getAttribute("data-conflict")), fx.expect.conflicts.map((c) => c.type));
    for (const e of conflictsShown(m.root)) assert.ok(!e.textContent.startsWith("Konflik tata letak"), `teks khusus untuk ${e.getAttribute("data-conflict")}`);
    for (const d of fx.doc.devices) for (const mon of d.monitors) assert.ok(card(m.root, d.device, mon.id), `kartu ${d.device}:${mon.id}`);
    m.panel.unmount();
  });
}

test("jawaban req lama dibuang; hanya req terbaru digambar", async () => {
  const fx = fixtures.find((f) => f.name === "dua-perangkat-kiri-kanan") ?? fixtures[1];
  const m = await boot({ reply: { doc: fx.doc, detected: toDetected(fx), routes: [], conflicts: [] }, state: toState(fx) });
  const dev = cards(m.root)[0].getAttribute("data-device");
  key(cards(m.root)[0], "ArrowUp");
  await tick(DEBOUNCE);
  key(card(m.root, dev, cards(m.root)[0].getAttribute("data-monitor")), "ArrowUp");
  await tick(DEBOUNCE);
  const r1 = m.previews[0].req;
  assert.deepEqual(m.previews.map((p) => p.req), [r1, r1 + 1]);
  const ev = (req, routes) => m.ipc.emit(m.ipc.EVENTS.layout_preview, { type: "layout_preview", req, routes, conflicts: [] });
  ev(r1, fx.expect.routes);
  assert.deepEqual(drawn(m.root), [], "req lama sudah usang");
  ev(r1 + 1, fx.expect.routes.slice(0, 1));
  assert.equal(drawn(m.root).length, 1);
  ev(r1, fx.expect.routes);
  assert.equal(drawn(m.root).length, 1, "jawaban lama yang datang telat tetap dibuang");
  m.panel.unmount();
});

test("peer jadi offline antara pratinjau dan Terapkan: gambar = jawaban layout_apply", async () => {
  const fx = fixtures.find((f) => f.name === "dua-perangkat-kiri-kanan") ?? fixtures[1];
  const st = toState(fx);
  const peerId = st.peers[0].id;
  const applyAnswer = { routes: [], conflicts: [{ type: "monitor_unplaced", monitor: [peerId, "b"] }] };
  const m = await boot({ reply: { doc: fx.doc, detected: toDetected(fx), routes: [], conflicts: [] }, state: st, apply: applyAnswer, answer: () => ({ routes: fx.expect.routes, conflicts: [] }) });
  key(cards(m.root)[0], "ArrowUp");
  await tick(DEBOUNCE);
  await tick();
  assert.deepEqual(drawn(m.root), fx.expect.routes, "pratinjau lama menggambar rute");
  const off = clone(st);
  off.peers[0].online = false;
  m.ipc.emit(m.ipc.EVENTS.state, off); // event state; panel menerima lewat update dari app.js
  m.panel.update(off);
  assert.ok(m.root.querySelectorAll("[data-badge]").some((b) => b.getAttribute("data-badge") === "offline"));
  button(m.root, "apply").click();
  await tick();
  assert.equal(m.applies.length, 1);
  assert.deepEqual(drawn(m.root), [], "rute pratinjau lama tidak dipakai");
  assert.deepEqual(conflictsShown(m.root).map((e) => e.getAttribute("data-conflict")), ["monitor_unplaced"]);
  assert.match(statusText(m.root), /applied on this computer/);
  await tick(DEBOUNCE);
  assert.equal(m.previews.length, 1, "Terapkan tidak memicu pratinjau baru");
  m.panel.unmount();
});

const twoDevs = () => ({
  doc: { version: 2, devices: [
    { device: "self", x: 0, y: 0, monitors: [{ id: "a", x: 0, y: 0, w: 100, h: 100 }] },
    { device: "b".repeat(64), x: 100, y: 0, monitors: [{ id: "b", x: 0, y: 0, w: 100, h: 100 }] },
  ], unplaced: [], unplaced_monitors: [] },
  detected: [], routes: [{ from: ["self", "a"], to: ["b".repeat(64), "b"], side: "right", start: 0, end: 100 }], conflicts: [],
});
// layout_get and AppState carry MonitorInfo. The saved document uses only
// relative rectangles. Keep these separate so an edit preserves both bases.
const detectedMonitors = monitors => monitors.map((m, i) => ({ ...m, scale_milli: 1000, primary: i === 0 }));
const detectedGroup = ({ device, monitors }) => ({ device, monitors: detectedMonitors(monitors) });
const syncMetadata = (revision, auto = false) => ({ revision, updated_at_ms: 1700000000000, origin: "1".repeat(64), auto });
const movedEdge = (dy = -10) => [{ ...twoDevs().routes[0], start: Math.max(0, dy), end: Math.min(100, 100 + dy) }];

test("benturan lewat panah ditolak: kembali ke draf valid, tanpa pratinjau", async () => {
  const m = await boot({ reply: twoDevs() });
  assert.equal(drawn(m.root).length, 1, "rute dari layout_get digambar");
  key(card(m.root, "self", "a"), "ArrowRight");
  assert.equal(card(m.root, "self", "a").getAttribute("data-x"), "0");
  assert.equal(m.root.querySelector("[data-status]").hasAttribute("data-error"), true);
  assert.match(statusText(m.root), /overlap/);
  await tick(DEBOUNCE);
  assert.equal(m.previews.length, 0);
  button(m.root, "apply"); // tombol berlabel
  assert.equal(button(m.root, "apply").textContent, "Apply");
  m.panel.unmount();
});

test("Batal mengembalikan susunan aktif dan rute aktif", async () => {
  const m = await boot({ reply: twoDevs() });
  key(card(m.root, "self", "a"), "ArrowUp", { shiftKey: true });
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-100");
  assert.deepEqual(drawn(m.root), [], "draf berubah: segmen menunggu backend");
  button(m.root, "cancel").click();
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "0");
  assert.equal(drawn(m.root).length, 1);
  await tick(DEBOUNCE);
  assert.equal(m.previews.length, 0, "pratinjau tertunda dibuang");
  m.panel.unmount();
});

test("Identifikasi memanggil identify_monitors dan menampilkan jumlah", async () => {
  const m = await boot({ reply: twoDevs() });
  button(m.root, "identify").click();
  await tick();
  assert.ok(m.ipc.calls().some((c) => c.cmd === "identify_monitors"));
  assert.match(statusText(m.root), /3 monitor/);
  m.panel.unmount();
});

test("nomor pada peta mengikuti layar fisik, termasuk layar terdeteksi yang belum ditempatkan", async () => {
  const r = twoDevs();
  const [a, b] = r.doc.devices;
  r.detected = [
    { device: a.device, monitors: detectedMonitors([a.monitors[0], { ...a.monitors[0], id: "cadangan" }]) },
    detectedGroup(b),
  ];
  const m = await boot({ reply: r });
  assert.equal(card(m.root, "self", "a").querySelector("strong").textContent, "Monitor 1");
  assert.equal(card(m.root, B, "b").querySelector("strong").textContent, "Monitor 3");
  const state = clone(readRawFixtures().state);
  state.layout = { ...r, detected: [detectedGroup(a), r.detected[1]] };
  m.panel.update(state);
  assert.equal(card(m.root, B, "b").querySelector("strong").textContent, "Monitor 2");
  assert.match(card(m.root, B, "b").getAttribute("aria-label"), /Monitor 2/);
  m.panel.unmount();
});

test("Saved screens use readable numbers. Only an undetected screen can be removed and only Apply saves it", async t => {
  const reply = twoDevs();
  const [local, offline] = reply.doc.devices;
  const old = { ...clone(offline), device: "c".repeat(64), x: 200 };
  old.monitors[0].id = "hidden-hardware-identifier";
  reply.doc.devices.unshift(old);
  reply.detected = [detectedGroup(local)];
  reply.routes = [];
  const state = { ...readRawFixtures().state, layout: reply, roster: [],
    peers: [{ id: offline.device, name: "MacBook Pro", online: false, monitors: [] }] };
  const m = await boot({ reply, state });
  t.after(() => m.panel.unmount());
  const stale = () => card(m.root, old.device, old.monitors[0].id);
  const remove = () => button(m.root, "remove-display");
  const offlineCard = card(m.root, offline.device, "b");
  assert.match(offlineCard.getAttribute("aria-label"), /^Monitor 2 Offline, MacBook Pro/);
  assert.match(stale().getAttribute("aria-label"), /^Monitor 3 Not detected, Saved computer/);
  assert.doesNotMatch(stale().getAttribute("data-tooltip"), /hardware|cccccccc/);
  assert.equal(m.root.querySelectorAll('[data-action="remove-display"]').length, 1);
  assert.equal(remove().textContent, "Remove Monitor 3");
  assert.ok(remove().getAttribute("aria-label").startsWith(remove().textContent));
  assert.match(remove().getAttribute("aria-label"), /Saved computer.*draft/);
  remove().click();
  assert.equal(stale(), undefined);
  assert.equal(m.applies.length, 0);
  assert.match(statusText(m.root), /removed from this draft/);
  button(m.root, "cancel").click();
  assert.ok(stale());
  assert.equal(m.applies.length, 0);
  remove().click();
  button(m.root, "apply").click();
  await tick();
  assert.equal(m.applies.length, 1);
  assert.deepEqual(m.applies[0].doc.devices, [local, offline]);
  assert.deepEqual(m.applies[0].base, reply.doc);
});

test("A roster entry or a new detection protects a saved computer from cleanup", async t => {
  const reply = twoDevs();
  const [local, other] = reply.doc.devices;
  reply.detected = [detectedGroup(local)];
  const state = { ...readRawFixtures().state, layout: reply, peers: [], roster: [{id: other.device, name: "Studio"}] };
  const m = await boot({ reply, state });
  t.after(() => m.panel.unmount());
  assert.equal(button(m.root, "remove-display"), null);
  m.panel.update({ ...state, roster: [] });
  const stale = button(m.root, "remove-display");
  assert.ok(stale);
  m.panel.update({ ...state, roster: [], layout: { ...reply, detected: [...reply.detected, detectedGroup(other)] } });
  assert.equal(button(m.root, "remove-display"), null);
  stale.click();
  assert.equal(cards(m.root).length, 2);
  assert.equal(button(m.root, "apply").getAttribute("aria-disabled"), "true");
});

test("overlay fisik menampilkan nomor global melebihi jumlah maksimum per komputer", () => {
  const script = fs.readFileSync(path.join(UI_DIR, "identify.js"), "utf8");
  const label = { textContent: "", style: {} };
  vm.runInNewContext(script, { location: { search: "?number=33" }, URLSearchParams, document: { getElementById: () => label } });
  assert.equal(label.textContent, "33");
});

test("celah tiga piksel: petunjuk rute, Alt+panah satu piksel, panah merapatkan tepi", async () => {
  const r = twoDevs();
  const routes = r.routes;
  r.routes = [];
  r.doc.devices[1].x += 3;
  r.detected = r.doc.devices.map(detectedGroup);
  const m = await boot({ reply: r, answer: () => ({ routes, conflicts: [] }) });
  const warning = m.root.querySelector("[data-no-route]");
  assert.equal(warning.hidden, false);
  const screen = card(m.root, B, "b");
  key(screen, "ArrowLeft", { altKey: true });
  assert.equal(screen.getAttribute("data-x"), "102");
  key(screen, "ArrowLeft");
  assert.equal(screen.getAttribute("data-x"), "100");
  await tick(DEBOUNCE);
  assert.equal(warning.hidden, true);
  assert.equal(drawn(m.root).length, 1);
  m.panel.unmount();
});

test("galat perintah ditampilkan, tidak dilempar", async () => {
  const m = await boot({ reply: twoDevs() });
  const err = { code: "x", message: "Gagal menerapkan." };
  m.ipc.useFake({ handlers: { layout_apply: () => { throw err; } } });
  key(card(m.root, "self", "a"), "ArrowUp");
  button(m.root, "apply").click();
  await tick();
  assert.equal(statusText(m.root), "Gagal menerapkan.");
  assert.deepEqual(m.notes, ["Gagal menerapkan."]);
  m.panel.unmount();
});

test("konflik tak dikenal tetap ditampilkan generik; aksesibilitas dasar", async () => {
  const r = twoDevs();
  r.conflicts = [{ type: "tipe_baru" }];
  const m = await boot({ reply: r });
  assert.equal(conflictsShown(m.root)[0].textContent, "Check the monitor arrangement.");
  assert.equal(m.root.querySelector("[data-status]").getAttribute("aria-live"), "polite");
  for (const c of cards(m.root)) { assert.equal(c.getAttribute("tabindex"), "0"); assert.ok(c.getAttribute("aria-label")); }
  m.panel.unmount();
});

test("controller role is in details, separate from map receivers and offline status", async () => {
  const r = twoDevs();
  const st = clone(readRawFixtures().state);
  st.me.controller = true; st.controlled_by = null; st.focus = { mode: "local" }; delete st.layout;
  st.peers = [{ ...clone(st.peers[0]), id: "b".repeat(64), name: "PC B", online: false }];
  const m = await boot({ reply: r, state: st });
  const badges = (dev) => card(m.root, dev, dev === "self" ? "a" : "b").querySelectorAll("[data-badge]").map((b) => b.textContent);
  assert.deepEqual(badges("self"), ["In use"]);
  const local = card(m.root, "self", "a");
  assert.match(local.getAttribute("aria-label"), /^Monitor 1 In use, /);
  assert.doesNotMatch(local.getAttribute("aria-label"), /arrow keys/);
  const description = m.root.querySelector(`[id="${local.getAttribute("aria-describedby")}"]`);
  assert.match(description.textContent, /arrow keys.*10 pixels.*Alt.*1 pixel.*Shift.*100 pixels/);
  assert.match(m.root.querySelector('[data-device-row="self"]').querySelector('[data-badge="pengendali"]').textContent, /Controller/);
  assert.deepEqual(badges("b".repeat(64)), ["Offline"]);
  m.panel.unmount();
});

test("receiver follows session updates without moving selection or replacing the map for transfers", async () => {
  const st = readRawFixtures().state;
  delete st.layout;
  st.peers[0].id = B;
  st.controlled_by = null;
  st.focus = { mode: "remote", peer: B };
  const reply = twoDevs();
  reply.doc.devices[1].monitors.push({ id: "b2", x: 100, y: 0, w: 100, h: 100 });
  const m = await boot({ reply, state: st });
  const local = card(m.root, "self", "a");
  const remote = card(m.root, B, "b");
  const receiving = () => m.root.querySelectorAll("[data-receiving]").map(c => c.getAttribute("data-monitor"));
  local.click();
  assert.equal(local.getAttribute("aria-pressed"), "true");
  assert.deepEqual(receiving(), ["b", "b2"]);
  assert.match(remote.getAttribute("aria-label"), /Receiving input/);
  assert.doesNotMatch(local.getAttribute("aria-label"), /Receiving input/);
  const route = m.root.querySelector("[data-route]");
  m.panel.update({ ...st, transfers: [] });
  assert.equal(m.root.querySelector("[data-route]"), route, "transfer progress must not trigger a layout redraw");
  m.panel.update({ ...st, controlled_by: { peer: B, broadcast: false } });
  assert.deepEqual(receiving(), ["a"]);
  assert.match(local.getAttribute("aria-label"), /^Monitor \d+ Receiving input, .*This computer/);
  m.panel.update({ ...st, focus: { mode: "broadcast", members: [{ peer: B, monitor: 0 }], broadcast_mode: "keyboard" } });
  assert.deepEqual(receiving(), ["b", "b2"]);
  assert.equal(remote.querySelector('[data-badge="receiver"]').textContent, "Keyboard");
  assert.equal(local.getAttribute("aria-pressed"), "true");
  m.panel.update({ ...st, pointer_on: B });
  assert.equal(remote.querySelector('[data-badge="receiver"]').textContent, "Pointer here");
  m.ctx.os = "macos";
  m.panel.update({ ...st, settings: { shared_pointer: true }, focus: { mode: "local" } });
  assert.deepEqual(receiving(), []);
  assert.equal(remote, card(m.root, B, "b"));
  assert.ok(!m.ipc.calls().some(c => c.cmd === "focus_set" || c.cmd === "layout_preview"));
  m.panel.unmount();
});

test("compact monitors retain exact crossing edges and full device labels independent of selection", async () => {
  const reply = twoDevs();
  const [local, remote] = reply.doc.devices;
  remote.monitors.push({ id: "portrait", x: 100, y: 0, w: 40, h: 120 });
  reply.detected = [local, remote].map(detectedGroup);
  const m = await boot({ reply });
  Object.assign(m.root.querySelector("[data-map]"), { clientWidth: 196, clientHeight: 106 });
  const name = "Office PC with two displays";
  const state = { me: { id: "local", name: "Laptop" }, peers: [{ id: B, name, online: true }],
    focus: { mode: "remote", peer: B }, layout: reply };
  m.panel.update(state);
  const first = card(m.root, "self", "a"), second = card(m.root, B, "b");
  const portrait = card(m.root, B, "portrait");
  assert.equal(portrait.hasAttribute("data-narrow"), true);
  assert.equal(portrait.style.width, "20px");
  assert.equal(portrait.style.height, "60px");
  assert.equal(second.getAttribute("data-tone"), portrait.getAttribute("data-tone"));
  const edge = parseFloat(first.style.left) + parseFloat(first.style.width);
  assert.equal(parseFloat(second.style.left), edge);
  const route = m.root.querySelector("[data-route]");
  assert.equal(parseFloat(route.style.left) + parseFloat(route.style.width) / 2, edge);
  assert.equal(route.style.height, first.style.height);
  const row = id => m.root.querySelector(`[data-legend-device="${id}"]`);
  first.click();
  assert.equal(row("self").hasAttribute("data-selected"), true);
  assert.equal(row(B).hasAttribute("data-selected"), false);
  assert.equal(row(B).querySelector("strong").textContent, `2, 3 · ${name}`);
  assert.equal(row(B).querySelector('[data-badge="receiver"]').textContent, "Receiving input");
  m.panel.update({ ...state, focus: { mode: "local" }, peers: [{ id: B, name, online: false }] });
  assert.equal(row("self").hasAttribute("data-selected"), true);
  assert.equal(row(B).querySelector("span").textContent, "Offline");
  assert.equal(row(B).querySelector('[data-badge="receiver"]'), null);
  m.panel.unmount();
});

test("move buttons adjust one selected group by 1, 10 or 100 px without saving or transferring control", async () => {
  const reply = twoDevs();
  reply.doc.devices[1].monitors.push({ id: "b2", x: 100, y: 0, w: 100, h: 100 });
  const m = await boot({ reply });
  const group = m.root.querySelector("[data-move-device]");
  const step = m.root.querySelector("[data-move-step]");
  const first = card(m.root, B, "b");
  const second = card(m.root, B, "b2");
  const move = dir => button(m.root, "move-" + dir).click();
  move("down");
  assert.equal(first.getAttribute("data-y"), "0");
  assert.equal(m.panel.showDevice(B), first);
  assert.equal(group.value, B);
  assert.equal(second.getAttribute("aria-pressed"), "true");
  move("left");
  assert.match(statusText(m.root), /overlap/);
  assert.equal(first.getAttribute("data-x"), "100");
  move("right");
  assert.equal(first.getAttribute("data-x"), "110");
  assert.equal(second.getAttribute("data-x"), "210");
  step.value = "1";
  move("up");
  assert.equal(first.getAttribute("data-y"), "-1");
  step.value = "100";
  move("down");
  assert.equal(second.getAttribute("data-y"), "99");
  group.value = "self";
  group.dispatch("change");
  assert.equal(first.getAttribute("aria-pressed"), "false");
  move("left");
  assert.equal(card(m.root, "self", "a").getAttribute("data-x"), "-100");
  await tick(DEBOUNCE);
  assert.equal(m.previews.length, 1);
  assert.ok(!m.ipc.calls().some(c => c.cmd === "focus_set" || c.cmd === "layout_apply"));
  button(m.root, "cancel").click();
  assert.equal(first.getAttribute("data-x"), "100");
  assert.equal(second.getAttribute("data-y"), "0");
  assert.equal(m.panel.showDevice("missing"), null);
  m.panel.unmount();
});

test("baki Belum ditempatkan berisi unplaced dari app_state.json; Tempatkan memindahkan ke devices", async () => {
  const m = await mountPanel("layout");
  await tick();
  m.panel.update(m.raw.state);
  const L = m.raw.state.layout.doc;
  assert.deepEqual(m.root.querySelectorAll("[data-unplaced-device]").map((e) => e.getAttribute("data-unplaced-device")), L.unplaced);
  assert.deepEqual(m.root.querySelectorAll("[data-unplaced-monitor]").map((e) => e.getAttribute("data-unplaced-monitor")), L.unplaced_monitors.map((u) => `${u.device}:${u.id}`));
  const before = cards(m.root).length;
  m.root.querySelector("[data-unplaced-monitor]").querySelector("button").click();
  assert.equal(cards(m.root).length, before + 1);
  assert.equal(m.root.querySelectorAll("[data-unplaced-monitor]").length, 0);
  await tick(DEBOUNCE);
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "layout_preview").length, 1);
  // perangkat tanpa monitor terdeteksi: tetap di baki, ada pesan galat
  m.root.querySelector("[data-unplaced-device]").querySelector("button").click();
  assert.equal(m.root.querySelectorAll("[data-unplaced-device]").length, L.unplaced.length);
  assert.match(statusText(m.root), /No monitors detected/);
  m.panel.unmount();
});

test("Tempatkan perangkat: diletakkan di kanan semua monitor, bebas benturan", async () => {
  const P = "c".repeat(64);
  const r = twoDevs();
  r.doc.unplaced = [P];
  r.detected = [{ device: P, monitors: [{ id: "p1", x: -1920, y: 5, w: 1920, h: 1080, scale_milli: 1000, primary: true }] }];
  const m = await boot({ reply: r });
  m.root.querySelector("[data-unplaced-device]").querySelector("button").click();
  const p1 = card(m.root, P, "p1");
  assert.equal(p1.getAttribute("data-x"), "200");
  assert.equal(p1.getAttribute("data-y"), "0");
  assert.equal(m.root.querySelectorAll("[data-unplaced-device]").length, 0);
  m.panel.unmount();
});

test("tata letak kosong: perangkat terdeteksi bisa ditempatkan dan disimpan", async () => {
  const state = readRawFixtures().state;
  delete state.layout;
  const mini = "c".repeat(64);
  const monitor = { x: 0, y: 0, w: 100, h: 80, scale_milli: 1000, primary: true };
  const reply = {
    doc: { version: 2, devices: [], unplaced: [], unplaced_monitors: [] },
    detected: [
      { device: state.me.id, monitors: [{ ...monitor, id: "macbook" }] },
      { device: mini, monitors: [{ ...monitor, id: "mini" }] },
      { device: "d".repeat(64), monitors: [] },
    ],
    routes: [],
    conflicts: [],
  };
  const m = await boot({ reply, state });
  const rows = () => m.root.querySelectorAll("[data-unplaced-device]");
  assert.deepEqual(rows().map((e) => e.getAttribute("data-unplaced-device")), ["self", mini]);

  rows()[0].querySelector("button").click();
  assert.deepEqual(rows().map((e) => e.getAttribute("data-unplaced-device")), [mini]);
  rows()[0].querySelector("button").click();
  assert.equal(rows().length, 0);
  assert.equal(card(m.root, mini, "mini").getAttribute("data-x"), "100");

  button(m.root, "apply").click();
  await tick();
  assert.deepEqual(m.applies[0].doc.devices.map((d) => d.device), ["self", mini]);
  assert.equal(rows().length, 0);
  m.panel.unmount();
});

// --- Perbaikan 1: balapan pratinjau, susunan aktif, sibuk, fokus ---
const B = "b".repeat(64);
const up = (m) => key(card(m.root, "self", "a"), "ArrowUp");
const emitPreview = (m, req, routes) => m.ipc.emit(m.ipc.EVENTS.layout_preview, { type: "layout_preview", req, routes, conflicts: [] });
/** Promise yang diselesaikan dari luar (layout_apply yang menunggu). */
const deferred = () => {
  let resolve, reject;
  const p = new Promise((ok, fail) => { resolve = ok; reject = fail; });
  return { p, resolve, reject };
};

function firstPair() {
  const layout = twoDevs();
  const [local, peer] = layout.doc.devices;
  // Non-zero device and monitor offsets, different sizes and a custom vertical alignment.
  Object.assign(local, { x: 100, y: -15, monitors: [{ id: "a", x: -85, y: 20, w: 101, h: 80 }] });
  Object.assign(peer, { x: 109, y: 45, monitors: [{ id: "b", x: 7, y: -20, w: 60, h: 51 }] });
  layout.routes[0].start = 25;
  layout.routes[0].end = 76;
  layout.detected = layout.doc.devices.map(detectedGroup);
  return { me: { id: "laptop", name: "Laptop" }, peers: [{ id: B, name: "Studio PC", online: true }], layout };
}

test("the two-screen shortcut previews each side, preserves the local display and only saves on Apply", async t => {
  const state = firstPair();
  const m = await boot({ reply: state.layout, state });
  t.after(() => m.panel.unmount());
  const side = key => button(m.root, "position-" + key);
  const check = (key, x, y) => {
    const screen = card(m.root, B, "b");
    assert.equal(side(key).getAttribute("aria-pressed"), "true");
    assert.deepEqual(["data-x", "data-y"].map(k => Number(screen.getAttribute(k))), [x, y]);
  };
  assert.equal(side("right").closest("[hidden]"), null);
  assert.match(m.root.querySelector('[id="layout-position-label"]').textContent, /Studio PC relative to this computer/);
  assert.ok(m.panel.showDevice(B) === side("right"));
  side("right").click();
  check("right", 116, 25);
  assert.equal(button(m.root, "apply").getAttribute("aria-disabled"), "true");
  side("above").click();
  check("above", 35, -46);
  side("below").click();
  check("below", 35, 85);
  side("right").click();
  check("right", 116, 19);
  button(m.root, "cancel").click();
  check("right", 116, 25);
  assert.deepEqual(drawn(m.root), state.layout.routes);
  side("left").click();
  check("left", -45, 19);
  await tick(DEBOUNCE);
  assert.equal(m.previews.length, 1);
  assert.equal(m.applies.length, 0);
  assert.deepEqual(drawn(m.root), [], "a placement cannot invent a crossing");
  const preview = m.previews[0];
  const expected = clone(state.layout.doc);
  Object.assign(expected.devices[1], { x: -52, y: 39 });
  assert.deepEqual(preview.doc, expected);
  const routes = [{ ...state.layout.routes[0], side: "left", start: 19, end: 70 }];
  emitPreview(m, preview.req, routes);
  assert.deepEqual(drawn(m.root), routes);
  button(m.root, "apply").click();
  side("below").click();
  await tick();
  assert.deepEqual(m.applies, [{ base: state.layout.doc, base_detected: state.layout.detected, doc: expected }]);
  check("left", -45, 19);
  assert.ok(!m.ipc.calls().some(c => c.cmd === "focus_set"));
});

test("choosing a computer in a three-screen row offers only free positions and keeps other screens in place", async t => {
  const state = firstPair();
  const C = "c".repeat(64);
  const third = { device: C, x: 176, y: 25, monitors: [{ id: "c", x: 0, y: 0, w: 60, h: 51 }] };
  state.peers.push({ id: C, name: "Office screen", online: true });
  state.layout.doc.devices.push(third);
  state.layout.detected.push(detectedGroup(third));
  const m = await boot({ reply: state.layout, state });
  t.after(() => m.panel.unmount());
  const side = (key) => button(m.root, "position-" + key);
  const x = (id, name) => Number(card(m.root, id, name).getAttribute("data-x"));
  const group = m.root.querySelector("[data-move-device]");
  const label = m.root.querySelector('[id="layout-position-label"]');
  assert.ok(side("left").closest("[hidden]"));
  assert.equal(m.panel.showDevice(C), side("left"));
  assert.equal(side("left").closest("[hidden]"), null);
  assert.match(label.textContent, /Office screen/);
  assert.equal(side("right").getAttribute("aria-disabled"), "true");
  assert.match(side("right").getAttribute("aria-label"), /Right.*Studio PC/);
  side("right").click();
  assert.equal(x(C, "c"), 176);
  assert.match(statusText(m.root), /Studio PC/);
  assert.equal(button(m.root, "apply").getAttribute("aria-disabled"), "true");
  side("left").click();
  assert.equal(x(C, "c"), -45);
  assert.equal(x(B, "b"), 116);
  assert.equal(x("self", "a"), 15);
  assert.equal(side("left").getAttribute("aria-pressed"), "true");
  group.value = B;
  group.dispatch("change");
  assert.match(label.textContent, /Studio PC/);
  assert.equal(side("right").getAttribute("aria-disabled"), "false");
  assert.equal(side("right").getAttribute("aria-label"), null);
  assert.match(side("left").getAttribute("aria-label"), /Office screen/);
  button(m.root, "undo").click();
  assert.equal(x(C, "c"), 176);
  assert.equal(side("left").getAttribute("aria-disabled"), "false");
  button(m.root, "redo").click();
  assert.equal(x(C, "c"), -45);
  group.value = "self";
  group.dispatch("change");
  assert.ok(side("left").closest("[hidden]"));
  side("below").click();
  assert.equal(x(C, "c"), -45);
  assert.equal(m.applies.length, 0);
  button(m.root, "apply").click();
  await tick();
  const [local, target, moved] = m.applies[0].doc.devices;
  assert.deepEqual([local, target], state.layout.doc.devices.slice(0, 2));
  assert.deepEqual(moved, { ...third, x: -45, y: 19 });
});

test("setup places one computer through the editor and never touches a draft or another computer", async t => {
  const state = firstPair();
  const m = await boot({ reply: state.layout, state });
  t.after(() => m.panel.unmount());
  const before = clone(state.layout.doc.devices);
  assert.equal(m.panel.sideChoices("e".repeat(64)), null);
  const choices = m.panel.sideChoices(B);
  assert.deepEqual(choices.sides.map(s => s.side), ["left", "right", "above", "below"]);
  assert.ok(choices.sides.every(s => !s.taken));
  // The current side needs no write.
  assert.equal(await m.panel.placeDevice(B, choices.side), true);
  assert.equal(m.applies.length, 0);
  const target = choices.side === "left" ? "right" : "left";
  assert.equal(await m.panel.placeDevice(B, target), true);
  assert.equal(m.applies.length, 1);
  assert.deepEqual(m.applies[0].doc.devices[0], before[0]);
  assert.equal(m.panel.sideChoices(B).side, target);
  button(m.root, "position-below").click();
  assert.equal(m.panel.sideChoices(B), null, "a draft belongs to the editor");
  assert.equal(await m.panel.placeDevice(B, "above"), false);
  assert.equal(m.applies.length, 1);
});

test("a side can be chosen with several displays, and with other computers offline or unplaced", async t => {
  const state = firstPair();
  const [local, peer] = state.layout.doc.devices;
  // A small portrait display on the left of this computer, and a second one
  // to the right of the other computer.
  local.monitors.push({ id: "a2", x: -135, y: 0, w: 50, h: 120 });
  peer.monitors.push({ id: "b2", x: 67, y: -40, w: 40, h: 90 });
  state.layout.detected = state.layout.doc.devices.map(detectedGroup);
  const C = "c".repeat(64), D = "d".repeat(64);
  const offline = { device: C, x: 0, y: -200, monitors: [{ id: "c", x: 0, y: 0, w: 60, h: 51 }] };
  state.layout.doc.devices.push(offline);
  state.layout.doc.unplaced.push(D);
  state.peers.push({ id: C, name: "Old laptop", online: false }, { id: D, name: "Spare", online: false });
  const m = await boot({ reply: state.layout, state });
  t.after(() => m.panel.unmount());
  const at = (id, name) => ["x", "y", "w", "h"].map(k => Number(card(m.root, id, name).getAttribute("data-" + k)));
  const before = [at("self", "a"), at("self", "a2"), at(C, "c")];
  const choices = m.panel.sideChoices(B);
  assert.equal(choices.side, "right");
  assert.ok(choices.sides.every(s => !s.taken));

  assert.equal(await m.panel.placeDevice(B, "left"), true);
  const [x, y, w, h] = at(B, "b2"), [px, py, , ph] = at("self", "a2");
  assert.equal(x + w, px, "the outer displays share an edge");
  assert.equal(y + Math.trunc((h - ph) / 2), py, "and their centres line up");
  assert.equal(at(B, "b")[0] + at(B, "b")[2], x, "displays of one computer stay together");
  assert.deepEqual([at("self", "a"), at("self", "a2"), at(C, "c")], before);
  assert.equal(m.panel.sideChoices(B).side, "left");
  assert.deepEqual(m.applies[0].doc.devices[2], offline);
  assert.deepEqual(m.applies[0].doc.unplaced, [D]);
});

test("a side covered by an offline computer is not offered", async t => {
  const state = firstPair();
  const C = "c".repeat(64);
  state.layout.doc.devices.push({ device: C, x: -60, y: 0, monitors: [{ id: "c", x: 0, y: 0, w: 60, h: 90 }] });
  state.peers.push({ id: C, name: "Old laptop", online: false });
  const m = await boot({ reply: state.layout, state });
  t.after(() => m.panel.unmount());
  const taken = Object.fromEntries(m.panel.sideChoices(B).sides.map(s => [s.side, s.taken]));
  assert.deepEqual(taken, { left: "Old laptop", right: null, above: null, below: null });
  assert.equal(await m.panel.placeDevice(B, "left"), false);
  assert.equal(m.applies.length, 0);
});

test("setup reports a position that could not be saved and keeps it as a draft", async t => {
  const state = firstPair();
  const m = await boot({ reply: state.layout, state, handlers: { layout_apply: () => { throw { code: "x", message: "Disk full" }; } } });
  t.after(() => m.panel.unmount());
  const { side } = m.panel.sideChoices(B);
  assert.equal(await m.panel.placeDevice(B, side === "left" ? "right" : "left"), false);
  assert.match(statusText(m.root), /Disk full/);
  assert.equal(button(m.root, "apply").getAttribute("aria-disabled"), "false");
});

test("quick placement requires a confirmed online pair whose drawn displays match the detected ones", async t => {
  const state = firstPair();
  const m = await boot({ reply: state.layout, state });
  t.after(() => m.panel.unmount());
  const left = button(m.root, "position-left");
  for (const change of [
    s => { s.peers = []; },
    s => { s.peers[0].online = false; },
    s => { s.peers[0].pending_pair = true; },
    s => { s.layout.detected.pop(); },
    s => { s.layout.detected[1].monitors.push({ id: "extra", x: 60, y: 0, w: 200, h: 100, scale_milli: 1000, primary: false }); },
    s => { s.layout.detected[0].monitors[0].id = "changed"; },
    s => { s.layout.doc.unplaced.push(B); },
    s => { s.layout.doc.unplaced_monitors.push({ device: B, id: "old" }); },
    s => { s.layout.conflicts.push({ type: "device_unplaced", device: "e".repeat(64) }); },
  ]) {
    const next = clone(state);
    change(next);
    m.panel.update(next);
    assert.ok(left.closest("[hidden]"), String(change));
    left.click();
    assert.equal(button(m.root, "apply").getAttribute("aria-disabled"), "true");
    m.panel.update(state);
    assert.equal(left.closest("[hidden]"), null);
  }
  left.click();
  const newer = clone(state);
  newer.layout.doc.devices[1].y++;
  newer.layout.routes[0].start++;
  newer.layout.routes[0].end++;
  m.panel.update(newer);
  assert.ok(left.closest("[hidden]"));
  button(m.root, "position-below").click();
  assert.equal(card(m.root, B, "b").getAttribute("data-x"), "-45");
  button(m.root, "cancel").click();
  assert.equal(left.closest("[hidden]"), null);
  assert.equal(card(m.root, B, "b").getAttribute("data-y"), "26");
  assert.equal(m.applies.length + m.previews.length, 0);
});

test("debounce 100 ms: belum ada pratinjau pada 50 ms, satu setelah 140 ms; dua panah berdekatan = satu pratinjau", async () => {
  const m = await boot({ reply: twoDevs() });
  up(m);
  await tick(50);
  assert.equal(m.previews.length, 0, "pratinjau ditunda");
  await tick(90);
  assert.equal(m.previews.length, 1);
  up(m);
  await tick(60);
  up(m);
  await tick(DEBOUNCE);
  assert.equal(m.previews.length, 2, "panah kedua dalam 100 ms menggabungkan pratinjau");
  assert.equal(m.previews[1].doc.devices[0].y, -30);
  m.panel.unmount();
});

test("jawaban req terbaru tiba saat timer draf berikutnya tertunda: dibuang", async () => {
  const m = await boot({ reply: twoDevs() });
  up(m);
  await tick(DEBOUNCE);
  up(m); // timer baru tertunda; draf sudah berbeda dari yang dipratinjau
  emitPreview(m, m.previews.at(-1).req, movedEdge());
  assert.deepEqual(drawn(m.root), [], "rute untuk draf lama tidak digambar");
  m.panel.unmount();
});

test("jawaban pratinjau tiba saat drag berlangsung: dibuang", async () => {
  const m = await boot({ reply: twoDevs() });
  up(m);
  await tick(DEBOUNCE);
  const map = m.root.querySelector("[data-map]");
  Object.assign(map, { setPointerCapture() {}, hasPointerCapture() { return false; } });
  card(m.root, "self", "a").dispatch("pointerdown", { pointerId: 1, clientX: 0, clientY: 0, button: 0, preventDefault() {} });
  emitPreview(m, m.previews.at(-1).req, movedEdge());
  assert.deepEqual(drawn(m.root), []);
  m.panel.unmount();
});

test("pratinjau beredar lalu susunan dimuat ulang dari state: jawaban lama tidak menimpa rute hasil load", async () => {
  const m = await boot({ reply: twoDevs() });
  up(m);
  key(card(m.root, "self", "a"), "ArrowDown"); // netto nol: draf bersih, pratinjau tetap dikirim
  await tick(DEBOUNCE);
  assert.equal(m.previews.length, 1);
  const st = clone(readRawFixtures().state);
  st.layout = twoDevs(); // layout baru (rute sama, konflik baru) -> load
  st.layout.conflicts = [{ type: "tipe_baru" }];
  m.panel.update(st);
  assert.equal(drawn(m.root).length, 1);
  emitPreview(m, m.previews[0].req, []);
  assert.equal(drawn(m.root).length, 1, "jawaban pratinjau lama dibuang setelah load");
  m.panel.unmount();
});

test("pratinjau beredar lalu Terapkan: jawaban lama tidak menimpa rute hasil layout_apply", async () => {
  const m = await boot({ reply: twoDevs(), apply: { routes: movedEdge(), conflicts: [] } });
  up(m);
  await tick(DEBOUNCE);
  button(m.root, "apply").click();
  await tick();
  assert.equal(drawn(m.root).length, 1, "rute hasil apply");
  emitPreview(m, m.previews[0].req, []);
  assert.equal(drawn(m.root).length, 1, "jawaban pratinjau lama dibuang");
  m.panel.unmount();
});

test("jawaban pratinjau tiba selama layout_apply menunggu: dibuang", async () => {
  const done = deferred();
  const m = await boot({ reply: twoDevs(), handlers: { layout_apply: (a) => done.p.then(() => ({ doc: a.doc, routes: [], conflicts: [] })) } });
  up(m);
  await tick(DEBOUNCE);
  button(m.root, "apply").click();
  emitPreview(m, m.previews[0].req, movedEdge());
  assert.deepEqual(drawn(m.root), [], "rute pratinjau tidak digambar saat sibuk");
  done.resolve();
  await tick();
  m.panel.unmount();
});

test("dokumen yang sudah bentrok: Terapkan tidak memanggil layout_apply", async () => {
  const r = twoDevs();
  r.doc.devices[1].x = 50;
  r.routes = [];
  const m = await boot({ reply: r });
  button(m.root, "apply").click();
  await tick();
  assert.equal(m.applies.length, 0);
  assert.match(statusText(m.root), /overlap/);
  m.panel.unmount();
});

test("layout state berubah saat draf kotor: draf dipertahankan, Batal kembali ke susunan aktif BARU", async () => {
  const m = await boot({ reply: twoDevs() });
  up(m);
  const st = clone(readRawFixtures().state);
  st.layout = { ...twoDevs(), routes: [], conflicts: [{ type: "monitor_unplaced", monitor: [B, "b"] }] };
  st.layout.doc.devices[1].x = 150;
  st.peers = [{ ...st.peers[0], id: B, online: false }];
  m.panel.update(st);
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10", "draf pengguna tidak ditimpa");
  assert.equal(card(m.root, B, "b").getAttribute("data-x"), "100");
  button(m.root, "cancel").click();
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "0");
  assert.equal(card(m.root, B, "b").getAttribute("data-x"), "150", "doc aktif baru");
  assert.deepEqual(drawn(m.root), [], "rute usang ke peer offline tidak digambar");
  assert.deepEqual(conflictsShown(m.root).map((e) => e.getAttribute("data-conflict")), ["monitor_unplaced"]);
  m.panel.unmount();
});

// --- Layar berubah saat draf kotor ---
const DISPLAYS_CHANGED = "The monitors changed. Your draft is preserved. Reload the latest layout before editing these displays.";
const mon = (id, x = 0, w = 100) => ({ id, x, y: 0, w, h: 100 });
/** twoDevs dengan detected terisi. */
const seen = () => {
  const reply = twoDevs();
  reply.detected = reply.doc.devices.map(detectedGroup);
  return reply;
};
const pushLayout = (m, layout, peers) => {
  const st = clone(readRawFixtures().state);
  st.layout = layout;
  if (peers) st.peers = peers.map((p) => ({ ...st.peers[0], ...p }));
  m.panel.update(st);
};

test("draf kotor dipertahankan sampai Reload setelah monitor berubah ukuran", async () => {
  const m = await boot({ reply: seen() });
  up(m);
  const next = seen();
  next.doc.devices[0].monitors[0].w = 200;
  next.doc.devices[1].x = 200;
  next.detected[0].monitors[0].w = 200;
  pushLayout(m, next);
  assert.equal(statusText(m.root), DISPLAYS_CHANGED);
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10", "draf dipertahankan");
  button(m.root, "cancel").click();
  assert.equal(card(m.root, "self", "a").getAttribute("data-w"), "200", "ukuran baru");
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "0", "draf dibuang");
  assert.equal(button(m.root, "apply").getAttribute("aria-disabled"), "true");
  await tick(DEBOUNCE);
  assert.equal(m.previews.length, 0, "pratinjau draf lama dibatalkan");
  m.panel.unmount();
});

test("monitor baru pada perangkat yang sudah ditempatkan muncul sesudah Reload", async () => {
  const m = await boot({ reply: seen() });
  up(m);
  const next = seen();
  next.doc.devices[1].monitors.push(mon("b2", 100));
  next.detected[1].monitors.push({ ...mon("b2", 100), scale_milli: 1000, primary: false });
  pushLayout(m, next);
  assert.equal(statusText(m.root), DISPLAYS_CHANGED);
  assert.ok(!card(m.root, B, "b2"));
  button(m.root, "cancel").click();
  assert.ok(card(m.root, B, "b2"));
  m.panel.unmount();
});

test("draf kotor + peer luring lalu daring lagi: draf dipertahankan", async () => {
  const m = await boot({ reply: seen() });
  up(m);
  const off = seen();
  off.detected.pop();
  off.routes = [];
  pushLayout(m, off, [{ id: B, online: false }]);
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
  pushLayout(m, seen(), [{ id: B, online: true }]);
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10", "draf pengguna tidak ditimpa");
  assert.equal(statusText(m.root), "");
  assert.match(draftText(m.root), /^Unsaved changes/);
  m.panel.unmount();
});

test("layar berubah saat Terapkan berjalan lalu gagal: draf bertahan sampai Reload", async () => {
  const done = deferred();
  const m = await boot({ reply: seen(), handlers: { layout_apply: () => done.p.then(() => { throw new Error("gagal"); }) } });
  up(m);
  button(m.root, "apply").click();
  const next = seen();
  next.doc.devices[0].monitors[0].w = 200;
  next.doc.devices[1].x = 200;
  next.detected[0].monitors[0].w = 200;
  pushLayout(m, next);
  assert.equal(card(m.root, "self", "a").getAttribute("data-w"), "100", "draf tidak disentuh selama sibuk");
  done.resolve();
  await tick();
  assert.equal(card(m.root, "self", "a").getAttribute("data-w"), "100");
  button(m.root, "cancel").click();
  assert.equal(card(m.root, "self", "a").getAttribute("data-w"), "200");
  assert.deepEqual(m.notes, ["gagal"]);
  assert.equal(button(m.root, "apply").getAttribute("aria-disabled"), "true");
  m.panel.unmount();
});

test("peer kembali daring dengan monitor berbeda: Reload memuat bentuk baru", async () => {
  const m = await boot({ reply: seen() });
  up(m);
  const off = seen();
  off.detected.pop();
  off.routes = [];
  pushLayout(m, off, [{ id: B, online: false }]);
  const back = seen();
  back.doc.devices[1].monitors[0].w = 300;
  back.detected[1].monitors[0].w = 300;
  pushLayout(m, back, [{ id: B, online: true }]);
  assert.equal(statusText(m.root), DISPLAYS_CHANGED);
  button(m.root, "cancel").click();
  assert.equal(card(m.root, B, "b").getAttribute("data-w"), "300");
  m.panel.unmount();
});

test("Terapkan gagal setelah dua state: yang dimuat susunan backend TERBARU", async () => {
  const done = deferred();
  const m = await boot({ reply: seen(), handlers: { layout_apply: () => done.p.then(() => { throw new Error("gagal"); }) } });
  up(m);
  button(m.root, "apply").click();
  const a = seen();
  a.doc.devices[0].monitors[0].w = 200;
  a.doc.devices[1].x = 200;
  a.detected[0].monitors[0].w = 200;
  pushLayout(m, a);
  const b = clone(a);
  b.doc.devices[1].x = 500; // layar sama, susunan berbeda
  b.routes = [];
  pushLayout(m, b);
  done.resolve();
  await tick();
  button(m.root, "cancel").click();
  assert.equal(card(m.root, B, "b").getAttribute("data-x"), "500");
  m.panel.unmount();
});

test("layout_get tiba saat draf kotor: detected tetap tersimpan untuk Tempatkan", async () => {
  const P = "c".repeat(64);
  const r = twoDevs();
  r.doc.unplaced = [P];
  r.detected = [{ device: P, monitors: [{ id: "p1", x: 0, y: 0, w: 10, h: 10, scale_milli: 1000, primary: true }] }];
  const got = deferred();
  const m = await boot({ reply: r, handlers: { layout_get: () => got.p } });
  const st = clone(readRawFixtures().state);
  st.layout = { ...clone(r), detected: [] };
  m.panel.update(st); // susunan dari state, tanpa monitor yang terdeteksi
  up(m);
  got.resolve(clone(r));
  await tick();
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
  m.root.querySelector("[data-unplaced-device]").querySelector("button").click();
  assert.ok(card(m.root, P, "p1"), "detected dari layout_get dipakai");
  m.panel.unmount();
});

test("Tempatkan ditolak dan tombolnya nonaktif selama Terapkan berjalan", async () => {
  const P = "c".repeat(64);
  const r = twoDevs();
  r.doc.unplaced = [P];
  r.detected = [{ device: P, monitors: [{ id: "p", x: 0, y: 0, w: 10, h: 10, scale_milli: 1000, primary: true }] }];
  const done = deferred();
  const m = await boot({ reply: r, handlers: { layout_apply: (a) => done.p.then(() => ({ doc: a.doc, routes: [], conflicts: [] })) } });
  key(card(m.root, "self", "a"), "ArrowUp");
  button(m.root, "apply").click();
  const place = m.root.querySelector("[data-unplaced-device]").querySelector("button");
  assert.ok(place.hasAttribute("disabled"), "Tempatkan nonaktif saat sibuk");
  place.click();
  assert.equal(card(m.root, P, "p"), undefined, "tidak ditempatkan saat sibuk");
  done.resolve();
  await tick();
  assert.equal(card(m.root, P, "p"), undefined);
  const after = m.root.querySelector("[data-unplaced-device]").querySelector("button");
  assert.ok(!after.hasAttribute("disabled"), "aktif lagi setelah Terapkan");
  after.click();
  assert.ok(card(m.root, P, "p"));
  m.panel.unmount();
});

test("Apply/Batal saat sibuk: aria-disabled (bukan atribut disabled), klik tidak memanggil apa pun", async () => {
  const done = deferred();
  let calls = 0;
  const m = await boot({ reply: twoDevs(), handlers: { layout_apply: (a) => { calls++; return done.p.then(() => ({ doc: a.doc, routes: [], conflicts: [] })); } } });
  up(m);
  const apply = button(m.root, "apply"), cancel = button(m.root, "cancel");
  assert.ok(apply.getAttribute("aria-disabled") === "false", "aktif sebelum Terapkan");
  apply.click();
  for (const b of [apply, cancel]) {
    assert.ok(!b.hasAttribute("disabled"), "tanpa atribut disabled (fokus tidak jatuh ke body)");
    assert.ok(b.getAttribute("aria-disabled") === "true", "aria-disabled saat sibuk");
  }
  const before = statusText(m.root);
  apply.click();
  cancel.click();
  assert.ok(calls === 1, "Terapkan kedua tidak memanggil layout_apply");
  assert.ok(card(m.root, "self", "a").getAttribute("data-y") === "-10", "Batal tidak mengembalikan draf");
  assert.ok(statusText(m.root) === before, "Batal tidak mengubah status");
  done.resolve();
  await tick();
  // Susunan baru sudah tersimpan: tanpa perubahan lagi, keduanya tampil nonaktif sampai ada suntingan.
  for (const b of [apply, cancel]) assert.ok(b.getAttribute("aria-disabled") === "true", "tanpa perubahan");
  up(m);
  for (const b of [apply, cancel]) assert.ok(b.getAttribute("aria-disabled") === "false", "aktif lagi");
  m.panel.unmount();
});

test("fokus kartu bertahan setelah event layout_preview dan update(state)", async () => {
  const proto = Element.prototype;
  const had = Object.hasOwn(proto, "focus");
  proto.focus = function () { this.ownerDocument.activeElement = this; };
  try {
    const m = await boot({ reply: twoDevs() });
    up(m);
    assert.equal(m.doc.activeElement, card(m.root, "self", "a"), "panah memfokuskan kartu");
    await tick(DEBOUNCE);
    emitPreview(m, m.previews.at(-1).req, movedEdge());
    assert.equal(drawn(m.root).length, 1);
    assert.equal(m.doc.activeElement, card(m.root, "self", "a"), "fokus setelah layout_preview");
    const st = clone(readRawFixtures().state);
    delete st.layout;
    m.panel.update(st);
    assert.equal(m.doc.activeElement, card(m.root, "self", "a"), "fokus setelah update(state)");
    key(m.doc.activeElement, "ArrowUp"); // panah kedua mengenai kartu yang terfokus
    assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-20");
    m.panel.unmount();
  } finally {
    if (!had) delete proto.focus;
  }
});

// Shim fokus untuk DOM tiruan: focus() menyetel document.activeElement.
async function withFocus(fn) {
  const proto = Element.prototype;
  const had = Object.hasOwn(proto, "focus");
  proto.focus = function () { this.ownerDocument.activeElement = this; };
  try { await fn(); } finally { if (!had) delete proto.focus; }
}
const P = "c".repeat(64);
const withUnplaced = () => {
  const r = twoDevs();
  r.doc.unplaced = [P];
  r.doc.unplaced_monitors = [{ device: B, id: "b2" }];
  r.detected = [{ device: P, monitors: [{ id: "p", x: 0, y: 0, w: 10, h: 10, scale_milli: 1000, primary: true }] }, { device: B, monitors: [{ id: "b2", x: 100, y: 0, w: 10, h: 10, scale_milli: 1000, primary: true }] }];
  return r;
};
const placeBtn = (root, sel) => root.querySelector(sel)?.querySelector("button");
const stateNoLayout = () => { const st = clone(readRawFixtures().state); delete st.layout; return st; };

test("fokus tombol Tempatkan bertahan setelah event layout_preview", () => withFocus(async () => {
  const m = await boot({ reply: withUnplaced() });
  up(m);
  await tick(DEBOUNCE);
  placeBtn(m.root, "[data-unplaced-device]").focus();
  emitPreview(m, m.previews.at(-1).req, movedEdge());
  assert.equal(drawn(m.root).length, 1);
  assert.equal(m.doc.activeElement, placeBtn(m.root, "[data-unplaced-device]"), "fokus di tombol baris yang sama");
  m.panel.unmount();
}));

test("fokus tombol Tempatkan bertahan setelah update(state); baris hilang -> tombol baki pertama, lalu Terapkan", () => withFocus(async () => {
  const m = await boot({ reply: withUnplaced() });
  placeBtn(m.root, "[data-unplaced-monitor]").focus();
  m.panel.update(stateNoLayout());
  assert.equal(m.doc.activeElement, placeBtn(m.root, "[data-unplaced-monitor]"), "fokus di tombol baris yang sama");
  const st = stateNoLayout();
  st.layout = withUnplaced();
  st.layout.doc.unplaced_monitors = []; // baris monitor yang terfokus hilang
  m.panel.update(st);
  assert.equal(m.doc.activeElement, placeBtn(m.root, "[data-unplaced-device]"), "jatuh ke tombol baki pertama");
  const st2 = clone(st);
  st2.layout.doc.unplaced = [];
  st2.layout.detected = []; // peer tidak lagi terdeteksi, baki kosong
  m.panel.update(st2);
  assert.equal(m.doc.activeElement, button(m.root, "apply"), "jatuh ke Terapkan");
  m.panel.unmount();
}));

test("Tempatkan lewat keyboard: fokus pindah ke kartu yang baru ditempatkan", () => withFocus(async () => {
  const m = await boot({ reply: withUnplaced() });
  const b = placeBtn(m.root, "[data-unplaced-device]");
  b.focus();
  b.click();
  assert.ok(card(m.root, P, "p"), "ditempatkan");
  assert.equal(m.doc.activeElement, card(m.root, P, "p"), "fokus di kartu baru");
  key(m.doc.activeElement, "ArrowDown");
  assert.equal(card(m.root, P, "p").getAttribute("data-y"), "10", "panah menggeser kartu baru");
  m.panel.unmount();
}));

const startDragOn = (m, dev, mon) => {
  const map = m.root.querySelector("[data-map]");
  Object.assign(map, { setPointerCapture() {}, hasPointerCapture() { return false; }, releasePointerCapture() {} });
  card(m.root, dev, mon).dispatch("pointerdown", { pointerId: 1, clientX: 0, clientY: 0, button: 0, preventDefault() {} });
  return map;
};

test("layout state baru tiba selama drag: drag tidak ditimpa; Batal ke susunan baru", async () => {
  const m = await boot({ reply: twoDevs() });
  const map = startDragOn(m, "self", "a");
  // Sebelum pointermove pertama: draf masih bersih dan tanpa timer; hanya gerbang drag yang menahan load.
  const st = stateNoLayout();
  st.layout = twoDevs();
  st.layout.doc.devices[1].x = 150;
  st.layout.routes = [];
  m.panel.update(st);
  assert.equal(card(m.root, B, "b").getAttribute("data-x"), "100", "draf tidak diganti selama drag");
  map.dispatch("pointermove", { pointerId: 1, clientX: -200, clientY: 0 });
  const x = card(m.root, "self", "a").getAttribute("data-x");
  assert.notEqual(x, "0", "kartu mengikuti drag");
  m.panel.update({ ...st, layout: { ...st.layout, conflicts: [{ type: "tipe_baru" }] } });
  assert.equal(card(m.root, "self", "a").getAttribute("data-x"), x, "posisi drag tidak ditimpa");
  map.dispatch("pointerup", { pointerId: 1 });
  assert.equal(card(m.root, "self", "a").getAttribute("data-x"), x, "draf = posisi drag");
  assert.equal(card(m.root, B, "b").getAttribute("data-x"), "100");
  button(m.root, "cancel").click();
  assert.equal(card(m.root, "self", "a").getAttribute("data-x"), "0");
  assert.equal(card(m.root, B, "b").getAttribute("data-x"), "150", "susunan aktif baru");
  m.panel.unmount();
});

test("klik Tempatkan selama drag ditolak", async () => {
  const m = await boot({ reply: withUnplaced() });
  const map = startDragOn(m, "self", "a");
  placeBtn(m.root, "[data-unplaced-device]").click();
  assert.equal(card(m.root, P, "p"), undefined, "tidak ditempatkan selama drag");
  map.dispatch("pointerup", { pointerId: 1 });
  assert.equal(card(m.root, P, "p"), undefined);
  assert.ok(m.root.querySelector("[data-unplaced-device]"), "baris baki tetap ada");
  m.panel.unmount();
});

test("tanpa akses ke global Tauri dan tanpa fungsi kontak di berkas panel", () => {
  const src = fs.readFileSync(path.join(UI_DIR, "panels", "layout.js"), "utf8");
  assert.ok(!src.includes("__TAURI__"));
  assert.ok(!/contacts/i.test(src));
  assert.ok(!/from\s+["'][^"']*ipc\.js["']/.test(src), "ipc hanya lewat ctx");
});

test("status sinkronisasi dan tombol Susun otomatis menyusun semua perangkat & mengirim ke layout_apply", async () => {
  const reply = {
    doc: {
      version: 2,
      devices: [
        { device: "self", x: 0, y: 0, monitors: [{ id: "m0", x: 0, y: 0, w: 1920, h: 1080 }] },
      ],
      unplaced: [B],
      unplaced_monitors: [],
      sync: syncMetadata(3, true),
    },
    detected: [
      { device: "self", monitors: [{ id: "m0", x: 0, y: 0, w: 1920, h: 1080, scale_milli: 1000, primary: true }] },
      { device: B, monitors: [{ id: "m1", x: 0, y: 0, w: 1280, h: 720, scale_milli: 1000, primary: true }] },
    ],
    routes: [],
    conflicts: [],
  };
  const m = await boot({ reply, answer: () => ({ routes: [], conflicts: [] }) });
  const syncEl = m.root.querySelector("[data-sync-status]");
  assert.equal(syncEl.hasAttribute("hidden"), false);
  assert.match(syncEl.textContent, /Automatically arranged and saved on this computer/);
  assert.doesNotMatch(syncEl.textContent, /rev/, "nomor revisi internal tidak ditampilkan");

  button(m.root, "auto-arrange").click();
  await tick();
  assert.equal(m.previews.length, 1, "Susun otomatis memicu pratinjau langsung");
  assert.equal(m.previews[0].doc.devices.length, 2);
  assert.equal(m.previews[0].doc.devices[0].x, 0);
  assert.equal(m.previews[0].doc.devices[1].x, 1920);
  assert.equal(m.previews[0].doc.devices[1].y, 180);
  assert.match(syncEl.textContent, /Apply to save/);
  assert.doesNotMatch(statusText(m.root), /sync|all computers/i);

  button(m.root, "apply").click();
  await tick();
  assert.equal(m.applies.length, 1);
  assert.equal(m.applies[0].doc.devices.length, 2);
  m.panel.unmount();
});

test("layout revision does not imply delivery to offline or unsupported peers", async () => {
  const fx = fixtures.find((f) => f.name === "dua-perangkat-kiri-kanan");
  const reply = { doc: { ...fx.doc, sync: syncMetadata(2) }, detected: toDetected(fx), routes: [], conflicts: [] };
  const state = toState(fx);
  const m = await boot({ reply, state: { ...state, peers: [] } });
  const status = m.root.querySelector("[data-sync-status]");
  assert.equal(status.textContent, "Saved on this computer");
  for (const p of state.peers) {
    p.caps = [];
    p.name = state.me.name;
  }
  m.panel.update(state);
  assert.equal(status.textContent, "Saved on this computer");
  for (const c of cards(m.root)) assert.match(c.getAttribute("aria-label"), / · ID /);
  m.panel.unmount();
});

test("autoArrange mempertahankan peer offline yang belum terdeteksi di baki unplaced", async () => {
  const offlinePeer = "d".repeat(64);
  const reply = {
    doc: {
      version: 2,
      devices: [{ device: "self", x: 0, y: 0, monitors: [{ id: "m0", x: 0, y: 0, w: 1920, h: 1080 }] }],
      unplaced: [offlinePeer],
      unplaced_monitors: [],
    },
    detected: [{ device: "self", monitors: [{ id: "m0", x: 0, y: 0, w: 1920, h: 1080, scale_milli: 1000, primary: true }] }],
    routes: [],
    conflicts: [],
  };
  const m = await boot({ reply, answer: () => ({ routes: [], conflicts: [] }) });
  button(m.root, "auto-arrange").click();
  await tick();
  assert.deepEqual(m.previews[0].doc.unplaced, [offlinePeer]);
  assert.equal(m.root.querySelectorAll("[data-unplaced-device]").length, 1);
  m.panel.unmount();
});

test("Susun otomatis menyimpan posisi offline dan menempatkan layar aktif baru tanpa bertabrakan", async () => {
  const fx = fixtures.find((f) => f.name === "monitor-offline");
  const reply = { doc: clone(fx.doc), detected: toDetected(fx), routes: [], conflicts: [] };
  const offline = reply.doc.devices[1];
  reply.doc.unplaced_monitors.push({ device: offline.device, id: "cadangan" });
  const m = await boot({ reply, state: toState(fx) });
  button(m.root, "auto-arrange").click();
  // Hasil identik dengan susunan tersimpan (posisi offline utuh): tidak ada yang perlu diterapkan.
  assert.equal(button(m.root, "apply").getAttribute("aria-disabled"), "true");
  assert.match(statusText(m.root), /already matches/);
  button(m.root, "apply").click();
  await tick();
  assert.equal(m.applies.length, 0);
  m.panel.unmount();

  reply.detected.push({ device: B, monitors: [{ id: "baru", x: 0, y: 0, w: 1920, h: 1080, scale_milli: 1000, primary: true }] });
  const second = await boot({ reply });
  button(second.root, "auto-arrange").click();
  button(second.root, "apply").click();
  await tick();
  const saved = second.applies[0].doc;
  assert.deepEqual(saved.devices.find((d) => d.device === offline.device), offline);
  const { globalRects, collisions } = await lib("geometry");
  assert.equal(collisions(globalRects(saved)), false);
  const [local, added] = saved.devices;
  assert.equal(local.x + local.monitors[0].w, added.x);
  second.panel.unmount();
});

test("Susun otomatis yang menghasilkan susunan identik (sync otomatis) bukan perubahan", async () => {
  const reply = {
    doc: {
      version: 2,
      devices: [
        { device: "self", x: 0, y: 0, monitors: [{ id: "m0", x: 0, y: 0, w: 1920, h: 1080 }] },
        { device: B, x: 1920, y: 180, monitors: [{ id: "m1", x: 0, y: 0, w: 1280, h: 720 }] },
      ],
      unplaced: [],
      unplaced_monitors: [],
      sync: syncMetadata(4, true),
    },
    detected: [
      { device: "self", monitors: [{ id: "m0", x: 0, y: 0, w: 1920, h: 1080, scale_milli: 1000, primary: true }] },
      { device: B, monitors: [{ id: "m1", x: 0, y: 0, w: 1280, h: 720, scale_milli: 1000, primary: true }] },
    ],
    routes: [],
    conflicts: [],
  };
  const m = await boot({ reply, answer: () => ({ routes: [], conflicts: [] }) });
  button(m.root, "auto-arrange").click();
  assert.equal(button(m.root, "apply").getAttribute("aria-disabled"), "true");
  assert.match(statusText(m.root), /already matches/);
  button(m.root, "apply").click();
  await tick();
  assert.equal(m.applies.length, 0, "tidak mengirim layout_apply");
  m.panel.unmount();
});

test("gerakan yang kembali ke posisi tersimpan tidak diumumkan sebagai perubahan", async () => {
  const m = await boot({ reply: twoDevs() });
  key(card(m.root, "self", "a"), "ArrowUp");
  assert.equal(statusText(m.root), "");
  assert.match(draftText(m.root), /^Unsaved changes/);
  key(card(m.root, "self", "a"), "ArrowDown");
  assert.equal(statusText(m.root), "Restored the saved layout.");
  assert.equal(button(m.root, "apply").getAttribute("aria-disabled"), "true");
  m.panel.unmount();
});

function pressLayoutEnter(control, repeat = false) {
  let suppressed = false;
  key(control, "Enter", { repeat, preventDefault() { suppressed = true; } });
  if (!suppressed) control.dispatch("click", { detail: 0 });
  return !suppressed;
}

for (const gesture of ["held Enter", "double click", "triple click", "two presses", "two clicks"]) {
  test("layout replacement needs a fresh gesture after review " + gesture, async t => {
    const original = seen(), incoming = seen();
    incoming.doc.sync = syncMetadata(1);
    let latest = original;
    const m = await boot({ reply: original, handlers: { layout_get: () => clone(latest) } });
    t.after(() => m.panel.unmount());
    up(m);
    latest = incoming;
    pushLayout(m, incoming);
    const replace = button(m.root, "override");
    assert.ok(!replace.hidden);
    const first = gesture === "held Enter" || gesture === "two presses";
    if (first) assert.ok(pressLayoutEnter(replace));
    else replace.dispatch("click", { detail: 1 });
    assert.equal(replace.textContent, "Confirm replacement");
    assert.equal(m.applies.length, 0);
    if (first) pressLayoutEnter(replace, gesture === "held Enter");
    else replace.dispatch("click", { detail: gesture === "two clicks" ? 1 : 2 });
    if (gesture === "triple click") replace.dispatch("click", { detail: 3 });
    await tick();
    if (!gesture.startsWith("two ")) {
      assert.equal(m.applies.length, 0);
      assert.equal(replace.textContent, "Confirm replacement");
      assert.equal(m.ipc.calls().filter(c => c.cmd === "layout_get").length, 1);
      assert.ok(pressLayoutEnter(replace));
      await tick();
    }
    assert.equal(m.applies.length, 1);
    assert.deepEqual(m.applies[0].base, incoming.doc);
    assert.deepEqual(m.applies[0].base_detected, incoming.detected);
    assert.equal(m.applies[0].doc.devices[0].y, -10);
  });
}

test("a held Apply key cannot reload a conflicting layout and lose the draft", async t => {
  const original = seen(), incoming = seen();
  incoming.doc.sync = syncMetadata(2);
  let latest = original;
  const m = await boot({ reply: original, handlers: {
    layout_get: () => clone(latest),
    layout_apply: () => {
      latest = incoming;
      throw { code: "layout_conflict", message: "Layout conflict" };
    },
  } });
  t.after(() => m.panel.unmount());
  up(m);
  assert.ok(pressLayoutEnter(button(m.root, "apply")));
  await tick();
  const reload = button(m.root, "cancel");
  assert.equal(reload.textContent, "Reload latest layout");
  pressLayoutEnter(reload, true);
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
  assert.ok(!button(m.root, "override").hidden);
  assert.ok(pressLayoutEnter(reload));
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "0");
  assert.ok(button(m.root, "override").hidden);
  assert.equal(m.ipc.calls().filter(c => c.cmd === "layout_apply").length, 1);
});

test("a held layout key cannot apply, auto-arrange or repeatedly show monitor numbers", async t => {
  const m = await boot({ reply: seen() });
  t.after(() => m.panel.unmount());
  const self = card(m.root, "self", "a");
  key(self, "ArrowUp");
  key(self, "ArrowUp", { repeat: true });
  assert.equal(self.getAttribute("data-y"), "-20");
  for (const name of ["apply", "auto-arrange", "identify"]) {
    assert.equal(pressLayoutEnter(button(m.root, name), true), false, name);
  }
  assert.equal(self.getAttribute("data-y"), "-20");
  assert.equal(m.applies.length, 0);
  assert.equal(m.ipc.calls().filter(c => c.cmd === "identify_monitors").length, 0);
  assert.ok(pressLayoutEnter(button(m.root, "identify")));
  await tick();
  assert.equal(m.ipc.calls().filter(c => c.cmd === "identify_monitors").length, 1);
});

test("CAS retains the first base through conflict and confirms replacement on the latest", async () => {
  const original = seen();
  const incoming = seen();
  incoming.doc.sync = syncMetadata(1);
  let latest = original;
  const writes = [];
  const m = await boot({reply: original, handlers: {
    layout_get: () => latest,
    layout_apply: ({base, base_detected, doc}) => {
      if (JSON.stringify(base_detected) !== JSON.stringify(latest.detected) || JSON.stringify(base) !== JSON.stringify(latest.doc)) throw { code: "layout_conflict", message: "Layout conflict" };
      writes.push({base, base_detected, doc});
      return {...latest, doc};
    },
  }});
  up(m);
  latest = incoming;
  // The engine has a newer layout but the snapshot is still in transit.
  button(m.root, "apply").click();
  await tick();
  assert.deepEqual(writes, []);
  assert.deepEqual(m.ipc.calls().find(c => c.cmd === "layout_apply").args.base, original.doc);
  button(m.root, "override").click();
  assert.deepEqual(writes, []);
  button(m.root, "override").click();
  await tick();
  assert.deepEqual(writes[0].base, incoming.doc);
  assert.deepEqual(writes[0].base_detected, incoming.detected);
  assert.equal(writes[0].doc.devices[0].y, -10);
  m.panel.unmount();
});

test("a known monitor change prevents applying or overriding an incompatible draft", async () => {
  const first = seen();
  const latest = clone(first);
  latest.detected[0].monitors[0].w = 150;
  let server = first;
  const m = await boot({reply: first, handlers: {
    layout_get: () => server,
    layout_apply: ({base_detected}) => {
      assert.deepEqual(base_detected, first.detected);
      throw {code: "layout_conflict", message: "Displays changed"};
    },
  }});
  up(m);
  server = latest;
  pushLayout(m, latest);
  assert.equal(button(m.root, "apply").hidden, true);
  assert.equal(button(m.root, "override").hidden, true);
  button(m.root, "apply").click();
  await tick();
  button(m.root, "override").click();
  button(m.root, "override").click();
  await tick();
  assert.equal(m.ipc.calls().filter(c => c.cmd === "layout_apply").length, 0);
  assert.match(statusText(m.root), /Reload the latest layout/);
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
  m.panel.unmount();
});

test("adaptive display profiles follow the active layout and preserve an unsaved draft", async () => {
  const fx = fixtures.find((f) => f.name === "dua-perangkat-kiri-kanan");
  const reply = { doc: fx.doc, detected: toDetected(fx), routes: [], conflicts: [],
    profile: { count: 1, remembered: false, restored: false } };
  const state = toState(fx);
  const m = await boot({ reply, state });
  const badge = m.root.querySelector("[data-sync-status]");
  assert.match(badge.textContent, /New display combination · 1 saved profile$/);
  assert.equal(m.root.querySelector("[data-profile-hint]").hidden, false);
  const restored = { ...reply, profile: { count: 2, remembered: true, restored: true } };
  m.panel.update({ ...state, layout: restored });
  assert.equal(badge.textContent, "Display profile restored · 2 saved profiles");
  key(cards(m.root)[0], "ArrowUp");
  assert.match(badge.textContent, /unsaved changes/i);
  const changed = clone(restored);
  changed.detected[0].monitors[0].id = "external";
  changed.doc.devices[0].monitors[0].id = "external";
  m.panel.update({ ...state, layout: changed });
  assert.match(statusText(m.root), /draft is preserved/);
  assert.equal(m.applies.length, 0);
  button(m.root, "cancel").click();
  assert.equal(badge.textContent, "Display profile restored · 2 saved profiles");
  m.panel.unmount();
});

test("undo and redo affect only the current unsaved draft and remember one whole drag", async t => {
  const m = await boot({ reply: twoDevs() });
  t.after(() => m.panel.unmount());
  const undo = button(m.root, "undo");
  const redo = button(m.root, "redo");
  const at = () => card(m.root, "self", "a").getAttribute("data-y");
  assert.equal(undo.getAttribute("aria-disabled"), "true");
  up(m);
  up(m);
  undo.click();
  assert.equal(at(), "-10");
  undo.click();
  assert.equal(at(), "0");
  assert.equal(button(m.root, "apply").getAttribute("aria-disabled"), "true");
  redo.click();
  assert.equal(at(), "-10");
  const map = m.root.querySelector("[data-map]");
  card(m.root, "self", "a").dispatch("pointerdown", { button: 0, pointerId: 5, clientX: 0, clientY: 0 });
  map.dispatch("pointermove", { pointerId: 5, clientX: 0, clientY: -140 });
  map.dispatch("pointermove", { pointerId: 5, clientX: 0, clientY: -210 });
  map.dispatch("pointerup", { pointerId: 5 });
  const after = at();
  assert.notEqual(after, "-10");
  assert.equal(redo.getAttribute("aria-disabled"), "true");
  undo.click();
  assert.equal(at(), "-10");
  redo.click();
  assert.equal(at(), after);
  assert.equal(m.applies.length, 0);
  button(m.root, "apply").click();
  undo.click();
  await tick();
  assert.equal(m.applies.length, 1);
  assert.equal(at(), after);
  assert.equal(undo.getAttribute("aria-disabled"), "true");
  up(m);
  button(m.root, "cancel").click();
  assert.equal(undo.getAttribute("aria-disabled"), "true");
  assert.equal(redo.getAttribute("aria-disabled"), "true");
  assert.equal(at(), after);
});

test("keyboard history is scoped to the map and a changed draft needs fresh replacement consent", async t => {
  const m = await boot({ reply: twoDevs() });
  t.after(() => m.panel.unmount());
  up(m);
  const at = () => card(m.root, "self", "a");
  const command = (key, extra) => m.doc.dispatch("keydown", { key, target: at(), ...extra });
  for (const extra of [{ isComposing: true }, { keyCode: 229 }, { defaultPrevented: true }]) {
    at().dispatch("keydown", { key: "ArrowUp", ...extra });
    assert.equal(at().getAttribute("data-y"), "-10");
    command("z", { ctrlKey: true, ...extra });
    assert.equal(at().getAttribute("data-y"), "-10");
  }
  command("z", { ctrlKey: true, target: m.doc.createElement("input") });
  assert.equal(at().getAttribute("data-y"), "-10");
  command("z", { ctrlKey: true });
  assert.equal(at().getAttribute("data-y"), "0");
  command("Z", { metaKey: true, shiftKey: true });
  assert.equal(at().getAttribute("data-y"), "-10");
  const incoming = twoDevs();
  incoming.doc.devices[0].y = 55;
  incoming.routes = movedEdge(55);
  pushLayout(m, incoming);
  const replace = button(m.root, "override");
  replace.click();
  assert.match(replace.textContent, /Confirm/);
  up(m);
  assert.doesNotMatch(replace.textContent, /Confirm/);
  replace.click();
  assert.equal(m.applies.length, 0);
  assert.equal(m.ipc.calls().filter(c => c.cmd === "layout_get").length, 1);
  button(m.root, "cancel").click();
  assert.equal(at().getAttribute("data-y"), "55");
  command("z", { metaKey: true });
  assert.equal(at().getAttribute("data-y"), "55");
});

test("a canceled pointer gesture resubmits a missing route check for the restored draft", async t => {
  const m = await boot({ reply: twoDevs() });
  t.after(() => m.panel.unmount());
  const map = m.root.querySelector("[data-map]");
  up(m);
  await tick(DEBOUNCE);
  const first = m.previews.at(-1);
  card(m.root, "self", "a").dispatch("pointerdown", { pointerId: 1, clientX: 0, clientY: 0, button: 0 });
  emitPreview(m, first.req, movedEdge());
  map.dispatch("pointercancel", { pointerId: 1 });
  await tick(DEBOUNCE);
  assert.equal(m.previews.length, 2);
  const last = m.previews.at(-1);
  assert.notEqual(last.req, first.req);
  assert.deepEqual(last.doc, first.doc);
  emitPreview(m, last.req, movedEdge());
  assert.equal(drawn(m.root).length, 1);
  emitPreview(m, first.req, []);
  assert.equal(drawn(m.root).length, 1);
});

test("a late route response cannot draw over a remounted editor", async t => {
  const prior = await boot({ reply: seen() });
  up(prior);
  await tick(DEBOUNCE);
  const old = prior.previews.at(-1);
  prior.panel.unmount();
  const m = await boot({ reply: seen() });
  t.after(() => m.panel.unmount());
  key(card(m.root, "self", "a"), "ArrowDown");
  await tick(DEBOUNCE);
  const current = m.previews.at(-1);
  assert.notDeepEqual(old.doc, current.doc);
  emitPreview(m, old.req, movedEdge());
  assert.deepEqual(drawn(m.root), []);
  assert.notEqual(old.req, current.req);
  emitPreview(m, current.req, movedEdge(10));
  assert.equal(drawn(m.root).length, 1);
  assert.deepEqual(m.applies, []);
});

test("route checks wait for registration and discard superseded drafts", async t => {
  let release;
  const wait = new Promise(resolve => { release = resolve; });
  const m = await boot({ reply: seen(), registration: () => wait });
  t.after(() => m.panel.unmount());
  up(m);
  await tick(DEBOUNCE);
  up(m);
  await tick(DEBOUNCE);
  assert.equal(m.previews.length, 0);
  release();
  await new Promise(setImmediate);
  assert.equal(m.previews.length, 1);
  assert.equal(m.previews[0].doc.devices[0].y, -20);
  emitPreview(m, m.previews[0].req, movedEdge(-20));
  assert.equal(drawn(m.root).length, 1);
});

test("Check again reconnects a stalled preview subscription without losing edits", async t => {
  let release, registrations = 0;
  const wait = new Promise(resolve => { release = resolve; });
  const m = await boot({ reply: seen(), registration: () => ++registrations === 1 ? wait : Promise.resolve() });
  t.after(() => m.panel.unmount());
  t.mock.timers.enable({ apis: ["setTimeout"] });
  up(m);
  t.mock.timers.tick(DEBOUNCE);
  t.mock.timers.tick(5000);
  await new Promise(setImmediate);
  const retry = button(m.root, "retry-preview");
  assert.ok(!retry.hidden);
  assert.equal(m.previews.length, 0);
  retry.click();
  retry.click();
  await new Promise(setImmediate);
  release();
  await new Promise(setImmediate);
  assert.equal(registrations, 2);
  assert.equal(m.previews.length, 1);
  emitPreview(m, m.previews[0].req, movedEdge());
  assert.equal(drawn(m.root).length, 1);
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
  assert.deepEqual(m.applies, []);
});

test("an invalid route reply offers a new check without erasing the draft", async t => {
  const m = await boot({ reply: seen() });
  t.after(() => m.panel.unmount());
  up(m);
  await tick(DEBOUNCE);
  const req = m.previews.at(-1).req;
  emitPreview(m, req, [null]);
  const retry = button(m.root, "retry-preview");
  assert.ok(!retry.hidden);
  assert.equal(m.root.querySelector("[data-no-route]").hidden, true);
  retry.click();
  await new Promise(setImmediate);
  emitPreview(m, m.previews.at(-1).req, movedEdge());
  assert.equal(drawn(m.root).length, 1);
  assert.deepEqual(m.applies, []);
});

test("closing the editor while waiting for registration never sends the draft", async () => {
  let release;
  const wait = new Promise(resolve => { release = resolve; });
  const m = await boot({ reply: seen(), registration: () => wait });
  up(m);
  await tick(DEBOUNCE);
  m.panel.unmount();
  release();
  await new Promise(setImmediate);
  assert.equal(m.previews.length, 0);
  assert.deepEqual(m.applies, []);
});

test("the latest route check can be retried without saving or losing the draft", async t => {
  let attempts = 0;
  const m = await boot({ reply: seen(), handlers: {
    layout_preview: ({ req }) => {
      if (++attempts === 1) throw { message: "Connection interrupted" };
      queueMicrotask(() => emitPreview(m, req, movedEdge()));
    },
  } });
  t.after(() => m.panel.unmount());
  up(m);
  await tick(DEBOUNCE);
  const retry = button(m.root, "retry-preview");
  assert.equal(retry.hidden, false);
  assert.equal(m.root.querySelector("[data-no-route]").hidden, true);
  retry.click();
  retry.click();
  await tick(DEBOUNCE);
  assert.equal(attempts, 2);
  assert.equal(drawn(m.root).length, 1);
  assert.equal(retry.hidden, true);
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
  assert.deepEqual(m.applies, []);
});

test("old errors cannot replace newer layout results and missing events offer recovery", async t => {
  let reject;
  const requests = [];
  const m = await boot({ reply: seen(), handlers: {
    layout_preview: ({ req }) => {
      requests.push(req);
      if (requests.length === 1) return new Promise((_, fail) => { reject = fail; });
    },
  } });
  t.after(() => m.panel.unmount());
  t.mock.timers.enable({ apis: ["setTimeout"] });
  up(m);
  t.mock.timers.tick(DEBOUNCE);
  await new Promise(setImmediate);
  up(m);
  t.mock.timers.tick(DEBOUNCE);
  await new Promise(setImmediate);
  emitPreview(m, requests[1], movedEdge(-20));
  reject({ message: "Stale check failed" });
  await new Promise(setImmediate);
  assert.deepEqual(m.notes, []);
  assert.equal(drawn(m.root).length, 1);
  up(m);
  t.mock.timers.tick(DEBOUNCE);
  await new Promise(setImmediate);
  assert.equal(requests.length, 3);
  t.mock.timers.tick(5000);
  assert.equal(button(m.root, "retry-preview").hidden, false);
  button(m.root, "cancel").click();
  assert.equal(button(m.root, "retry-preview").hidden, true);
  emitPreview(m, requests[2], []);
  assert.equal(drawn(m.root).length, 1);
});

test("a malformed first display list offers Reload instead of an empty saved layout", async t => {
  let calls = 0;
  const m = await boot({ handlers: { layout_get: () => ++calls === 1 ? { ...seen(), doc: null } : seen() } });
  t.after(() => m.panel.unmount());
  const reload = button(m.root, "retry-load");
  assert.equal(reload.hidden, false);
  assert.ok(statusText(m.root).includes("Reload"));
  reload.click();
  reload.click();
  await tick();
  assert.equal(calls, 2);
  assert.equal(reload.hidden, true);
  assert.equal(cards(m.root).length, 2);
  assert.deepEqual(m.applies, []);
});

test("damaged display updates never replace a usable map or its draft", async t => {
  const m = await boot({ reply: seen() });
  t.after(() => m.panel.unmount());
  for (const broken of [
    { doc: null }, { routes: [null] }, { conflicts: [{ type: "overlap" }] },
    { conflicts: [{ type: "monitor_resized", monitor: ["self", "a"], was: {}, now: [] }] },
    { detected: [null] }, { doc: { ...seen().doc, devices: [{ device: "self" }] } },
    { doc: { ...seen().doc, version: 3 } }, { doc: { ...seen().doc, unplaced_monitors: [null] } },
  ]) {
    pushLayout(m, { ...seen(), ...broken });
    assert.equal(cards(m.root).length, 2);
    assert.equal(drawn(m.root).length, 1);
  }
  up(m);
  pushLayout(m, { ...seen(), doc: { ...seen().doc, devices: [null] } });
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
  assert.equal(button(m.root, "apply").hidden, false);
  assert.match(m.panel.restartBlock(), /Apply or cancel/);
  assert.deepEqual(m.applies, []);
});

for (const saved of [false, true]) {
  test("an incomplete save receipt checks the saved layout once without resubmitting " + saved, async t => {
    let calls = 0, writes = 0, disk = seen();
    const read = deferred();
    const m = await boot({ handlers: {
      layout_get: () => ++calls === 1 ? clone(disk) : read.p,
      layout_apply({ doc }) {
        writes++;
        if (saved) disk = { ...disk, doc: clone(doc), routes: movedEdge() };
        return { routes: [], conflicts: [] };
      },
    } });
    t.after(() => m.panel.unmount());
    up(m);
    button(m.root, "apply").click();
    await tick();
    assert.equal(calls, 2);
    assert.equal(button(m.root, "apply").getAttribute("aria-busy"), "true");
    button(m.root, "apply").click();
    read.resolve(clone(disk));
    await tick();
    assert.equal(writes, 1);
    assert.equal(calls, 2);
    assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
    assert.ok(!button(m.root, "apply").hasAttribute("aria-busy"));
    if (saved) {
      assert.equal(m.panel.restartBlock(), null);
      assert.match(statusText(m.root), /applied/);
    } else {
      assert.match(statusText(m.root), /could not confirm/i);
      assert.match(m.panel.restartBlock(), /Apply or cancel/);
      button(m.root, "undo").click();
      assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "0");
    }
  });
}

function checkedScreens() {
  const layout = twoDevs();
  layout.detected = layout.doc.devices.map(({ device, monitors }) => ({
    device, monitors: monitors.map(m => ({ ...m, scale_milli: 1000, primary: true })),
  }));
  layout.doc.sync = { revision: 4, updated_at_ms: 1800000000000, auto: false, origin: "e".repeat(64) };
  return layout;
}

const brokenLayouts = {
  "wrong sync type": l => { l.doc.sync = []; },
  "invalid revision": l => { l.doc.sync.revision = -1; },
  "unsafe revision": l => { l.doc.sync.revision = Number.MAX_SAFE_INTEGER + 1; },
  "fractional update time": l => { l.doc.sync.updated_at_ms = 1.2; },
  "missing origin": l => { delete l.doc.sync.origin; },
  "noncanonical origin": l => { l.doc.sync.origin = "A".repeat(64); },
  "nonboolean auto": l => { l.doc.sync.auto = "false"; },
  "invalid monitor scale": l => { delete l.detected[0].monitors[0].scale_milli; },
  "invalid primary flag": l => { l.detected[1].monitors[0].primary = 0; },
  "oversized monitor ID": l => { l.detected[0].monitors[0].id = "é".repeat(33); },
  "oversized origin offset": l => { l.doc.devices[0].x = 2 ** 31; },
  "invalid dimensions": l => { l.detected[1].monitors[0].w = 2 ** 32; },
  "unknown computer encoding": l => { l.doc.unplaced.push("other"); },
  "corrupt profile": l => { l.profile = { count: 1, restored: "false", remembered: false }; },
};

for (const [name, mutate] of Object.entries({ ...brokenLayouts,
  "detected list absent": l => { delete l.detected; },
})) {
  test("layout reads and snapshots reject " + name, async t => {
    const broken = checkedScreens();
    broken.doc.devices[0].y = 25;
    broken.routes = [];
    mutate(broken);
    const m = await boot({ reply: broken });
    t.after(() => m.panel.unmount());
    assert.equal(cards(m.root).length, 0);
    assert.equal(button(m.root, "retry-load").hidden, false);
    pushLayout(m, checkedScreens());
    assert.equal(cards(m.root).length, 2);
    pushLayout(m, broken);
    assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "0");
    up(m);
    pushLayout(m, broken);
    assert.equal(button(m.root, "apply").hidden, false);
    button(m.root, "apply").click();
    await tick();
    assert.equal(m.applies.length, 1);
    assert.deepEqual(m.applies[0].base, checkedScreens().doc);
    assert.deepEqual(m.applies[0].base_detected, checkedScreens().detected);
  });
}

for (const [name, mutate] of Object.entries(brokenLayouts)) {
  test("saving keeps edits after an unverified response with " + name, async t => {
    let reads = 0, writes = 0, saved;
    const m = await boot({ handlers: {
      layout_get() { return ++reads === 1 ? checkedScreens() : clone(saved); },
      layout_apply({ doc }) {
        writes++;
        saved = { ...checkedScreens(), doc: clone(doc), routes: [] };
        mutate(saved);
        return clone(saved);
      },
    } });
    t.after(() => m.panel.unmount());
    up(m);
    button(m.root, "apply").click();
    await tick();
    assert.equal(reads, 2);
    assert.equal(writes, 1);
    assert.match(statusText(m.root), /could not confirm/i);
    assert.match(m.panel.restartBlock(), /Apply or cancel/);
    assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
    button(m.root, "undo").click();
    assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "0");
    button(m.root, "redo").click();
    assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
  });
}

for (const [name, change] of Object.entries({
  "unknown source computer": { from: ["c".repeat(64), "a"] },
  "unknown destination screen": { to: [B, "elsewhere"] },
  "same screen": { to: ["self", "a"] },
  "non-touching side": { side: "left" },
  "before the shared edge": { start: -1 },
  "past the shared edge": { end: 91 },
})) {
  test("a mismatched route offers a new check for " + name, async t => {
    const base = checkedScreens();
    const m = await boot({ reply: base });
    t.after(() => m.panel.unmount());
    up(m);
    await tick(DEBOUNCE);
    const route = { ...base.routes[0], end: 90 };
    emitPreview(m, m.previews[0].req, [{ ...route, ...change }]);
    assert.deepEqual(drawn(m.root), []);
    const retry = button(m.root, "retry-preview");
    assert.ok(!retry.closest("[hidden]"));
    assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
    retry.click();
    await tick();
    emitPreview(m, m.previews.at(-1).req, [route]);
    assert.deepEqual(drawn(m.root), [route]);
    assert.equal(m.applies.length, 0);
  });
}

for (const receipt of ["success", "verified", "changed"]) {
  test("monitor changes remain visible after a late save " + receipt, async t => {
    const out = deferred(), verify = deferred();
    let reads = 0, writes = 0, submitted;
    const m = await boot({ handlers: {
      layout_get() { return ++reads === 1 ? checkedScreens() : verify.p; },
      layout_apply({ doc }) {
        writes++;
        submitted = { ...checkedScreens(), doc: clone(doc), routes: [] };
        return out.p;
      },
    } });
    t.after(() => m.panel.unmount());
    up(m);
    button(m.root, "apply").click();
    const resized = checkedScreens();
    resized.detected[1].monitors[0].w += 100;
    if (receipt === "verified") {
      out.resolve(null);
      await tick();
      assert.equal(reads, 2);
      pushLayout(m, resized);
      verify.resolve(submitted);
    } else {
      if (receipt === "success") pushLayout(m, resized);
      else submitted.detected = resized.detected;
      out.resolve(submitted);
    }
    await tick();
    assert.equal(writes, 1);
    assert.match(statusText(m.root), /monitors changed/i);
    assert.match(m.panel.restartBlock(), /Apply or cancel/);
    assert.equal(button(m.root, "apply").hidden, true);
    assert.equal(button(m.root, "override").hidden, true);
    assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
    assert.equal(button(m.root, "undo").getAttribute("aria-disabled"), "false");
  });
}

for (const source of ["local id", "resized monitor", "translated extra monitor"]) {
  test("a validated edge is drawn at the physical boundary for " + source, async t => {
    const layout = checkedScreens(), st = stateNoLayout();
    const remote = layout.doc.devices[1], self = layout.detected[0].monitors[0];
    if (source === "local id") {
      layout.routes[0].from = [st.me.id, "a"];
    } else if (source === "resized monitor") {
      remote.x = self.w = 150;
      layout.conflicts = [{ type: "monitor_resized", monitor: ["self", "a"], was: [100, 100], now: [150, 100] }];
    } else {
      remote.x = 200;
      self.x = -300;
      layout.detected[0].monitors.push({ ...self, id: "extra", x: -200, primary: false });
      layout.routes[0].from = ["self", "extra"];
    }
    const m = await boot({ reply: twoDevs() });
    t.after(() => m.panel.unmount());
    m.panel.update({ ...st, layout });
    assert.deepEqual(drawn(m.root), layout.routes);
    const line = m.root.querySelector("[data-route]");
    const boundary = Number.parseFloat(card(m.root, B, "b").style.left);
    assert.ok(Math.abs(Number.parseFloat(line.style.left) + 3 - boundary) < 0.01);
    assert.ok(Number.parseFloat(line.style.height) > 0);
    assert.equal(m.applies.length, 0);
  });
}

for (const [field, next] of [["scale_milli", 1500], ["primary", false]]) {
  test("a late receipt cannot dismiss a change to " + field, async t => {
    const written = deferred();
    let receipt;
    const m = await boot({ reply: checkedScreens(), handlers: { layout_apply({ doc }) {
      receipt = { doc: clone(doc), routes: [], conflicts: [] };
      return written.p;
    } } });
    t.after(() => m.panel.unmount());
    up(m);
    button(m.root, "apply").click();
    const changed = checkedScreens();
    changed.detected[0].monitors[0][field] = next;
    pushLayout(m, changed);
    written.resolve(receipt);
    await tick();
    assert.match(statusText(m.root), /monitors changed/i);
    assert.equal(button(m.root, "override").hidden, true);
    assert.equal(button(m.root, "undo").getAttribute("aria-disabled"), "false");
    assert.match(m.panel.restartBlock(), /Apply or cancel/);
  });
}

test("filling the first empty detection list also fills the save comparison", async t => {
  const got = deferred();
  const m = await boot({ handlers: { layout_get: () => got.p } });
  t.after(() => m.panel.unmount());
  pushLayout(m, twoDevs());
  up(m);
  got.resolve(seen());
  await tick();
  button(m.root, "apply").click();
  await tick();
  assert.equal(m.applies.length, 1);
  assert.deepEqual(m.applies[0].base_detected, seen().detected);
  assert.equal(m.applies[0].doc.devices[0].y, -10);
});

test("a delayed first read cannot restore a disconnected display list", async t => {
  const got = deferred();
  const m = await boot({ handlers: { layout_get: () => got.p } });
  t.after(() => m.panel.unmount());
  pushLayout(m, seen());
  pushLayout(m, twoDevs());
  up(m);
  got.resolve(seen());
  await tick();
  assert.equal(button(m.root, "auto-arrange").getAttribute("aria-disabled"), "true");
  button(m.root, "apply").click();
  await tick();
  assert.deepEqual(m.applies[0].base_detected, []);
});

test("a stale but complete save response is checked before discarding edits", async t => {
  let reads = 0, writes = 0;
  const m = await boot({ handlers: {
    layout_get: () => { reads++; return seen(); },
    layout_apply: () => { writes++; return seen(); },
  } });
  t.after(() => m.panel.unmount());
  up(m);
  button(m.root, "apply").click();
  await tick();
  assert.equal(reads, 2);
  assert.equal(writes, 1);
  assert.match(statusText(m.root), /could not confirm/i);
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
  button(m.root, "undo").click();
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "0");
});

for (const confirmed of [false, true]) {
  test("a concurrent display edit survives a late save response " + confirmed, async t => {
    const reply = deferred(), read = deferred();
    let reads = 0, writes = 0, submitted;
    const m = await boot({ handlers: {
      layout_get: () => ++reads === 1 ? seen() : read.p,
      layout_apply: ({ doc }) => { writes++; submitted = { ...seen(), doc, routes: movedEdge() }; return reply.p; },
    } });
    t.after(() => m.panel.unmount());
    up(m);
    button(m.root, "apply").click();
    if (!confirmed) {
      reply.resolve(null);
      await tick();
      assert.equal(reads, 2);
    }
    const other = seen();
    other.doc.devices[0].y = 30;
    other.routes = movedEdge(30);
    pushLayout(m, other);
    if (confirmed) reply.resolve(submitted);
    else read.resolve(submitted);
    await tick();
    assert.equal(writes, 1);
    assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
    assert.ok(!button(m.root, "override").hidden);
    assert.match(statusText(m.root), confirmed ? /newer layout/i : /could not confirm/i);
    button(m.root, "cancel").click();
    assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "30");
    assert.equal(m.panel.restartBlock(), null);
  });
}

function offlineLayout() {
  const layout = seen();
  layout.detected = layout.detected.slice(0, 1);
  layout.routes = [];
  return layout;
}

for (const source of ["conflict", "verify", "receipt"]) {
  for (const initiallyOnline of [true, false]) {
    test("reconnected displays supersede a stale " + source + " after peer toggles, online " + initiallyOnline, async t => {
      const pending = deferred(), writes = [];
      const original = initiallyOnline ? seen() : offlineLayout();
      let reads = 0;
      const m = await boot({ handlers: {
        layout_get: () => ++reads === 1 ? clone(original) : pending.p,
        layout_apply: args => {
          writes.push(clone(args));
          if (writes.length > 1) return { ...offlineLayout(), doc: args.doc };
          if (source === "conflict") throw { code: "layout_conflict", message: "Layout changed" };
          return source === "receipt" ? pending.p : null;
        },
      } });
      t.after(() => m.panel.unmount());
      const push = online => pushLayout(m, online ? seen() : offlineLayout(), [{ id: B, online }]);
      push(initiallyOnline);
      up(m);
      button(m.root, "apply").click();
      if (initiallyOnline) push(false);
      await tick();
      assert.equal(reads, source === "receipt" ? 1 : 2);
      push(true);
      push(false);
      const stale = seen();
      if (source !== "conflict") {
        stale.doc = clone(writes[0].doc);
        stale.routes = movedEdge();
      }
      pending.resolve(stale);
      await tick();
      assert.equal(writes.length, 1);
      assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
      assert.match(m.panel.restartBlock() ?? "", /Apply or cancel/);
      assert.equal(button(m.root, "undo").getAttribute("aria-disabled"), "false");
      button(m.root, "cancel").click();
      assert.deepEqual(drawn(m.root), []);
      assert.equal(m.panel.restartBlock(), null);
      assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "0");
      up(m);
      button(m.root, "apply").click();
      await tick();
      assert.equal(writes.length, 2);
      assert.deepEqual(writes[1].base_detected, offlineLayout().detected);
      assert.equal(writes[1].doc.devices[0].y, -10);
    });
  }
}

test("reconnected displays require renewed consent before overwriting the same layout", async t => {
  const pending = deferred();
  let reads = 0, writes = 0;
  const m = await boot({ handlers: {
    layout_get: () => ++reads === 1 ? seen() : pending.p,
    layout_apply: () => { writes++; return null; },
  } });
  t.after(() => m.panel.unmount());
  pushLayout(m, seen());
  up(m);
  pushLayout(m, offlineLayout());
  const override = button(m.root, "override");
  assert.ok(!override.hidden);
  override.click();
  override.click();
  assert.equal(reads, 2);
  pushLayout(m, seen());
  pushLayout(m, offlineLayout());
  pending.resolve(offlineLayout());
  await tick();
  assert.equal(writes, 0);
  assert.equal(override.textContent, "Replace latest with my draft");
  assert.match(statusText(m.root), /changed again/);
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
  button(m.root, "cancel").click();
  assert.deepEqual(drawn(m.root), []);
});

for (const source of ["conflict", "verification", "override", "receipt"]) {
  for (const update of ["before", "after", "coalesced"]) {
    test("a brief disconnect cannot erase the connected screen on " + source + " snapshot " + update, async t => {
      const read = deferred(), writes = [];
      const online = seen();
      const route = online.routes[0];
      online.routes.push({ ...route, from: route.to, to: route.from, side: "left" });
      if (source === "override") online.doc.sync = syncMetadata(4);
      let reads = 0;
      const m = await boot({ handlers: {
        layout_get: () => ++reads === 1 ? seen() : read.p,
        layout_apply: args => {
          writes.push(clone(args));
          if (writes.length > 1 || source === "override") return { ...seen(), doc: clone(args.doc), routes: movedEdge() };
          if (source === "conflict") throw { code: "layout_conflict", message: "Layout changed" };
          return source === "receipt" ? read.p : null;
        },
      } });
      t.after(() => m.panel.unmount());
      const publish = l => pushLayout(m, clone(l), [{ id: B, online: true }]);
      publish(source === "override" ? seen() : online);
      up(m);
      if (source === "override") {
        publish(online);
        button(m.root, "override").click();
        button(m.root, "override").click();
      } else button(m.root, "apply").click();
      await tick();
      const brief = offlineLayout();
      if (source === "override") brief.doc = clone(online.doc);
      if (source === "verification" || source === "receipt") brief.doc = clone(writes[0].doc);
      // Only the direct reply saw the disconnect. The next state may be
      // identical to the last one or the engine may coalesce it altogether.
      if (update === "before") publish(online);
      read.resolve(brief);
      await tick();
      if (update === "after") publish(online);
      const sent = Number(source !== "override");
      assert.equal(writes.length, sent);
      assert.equal(reads, source === "receipt" ? 1 : 2);
      assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
      assert.equal(button(m.root, "undo").getAttribute("aria-disabled"), "false");
      button(m.root, "cancel").click();
      assert.deepEqual(drawn(m.root), online.routes);
      assert.equal(m.panel.restartBlock(), null);
      up(m);
      button(m.root, "apply").click();
      await tick();
      assert.equal(writes.length, sent + 1);
      assert.deepEqual(writes.at(-1).base_detected, online.detected);
      assert.deepEqual(writes.at(-1).base, online.doc);
    });
  }
}

for (const source of ["conflict", "verification", "override"]) {
  for (const changedDoc of [false, true]) {
    test("a brief reconnect between snapshots cannot revive old routes on " + source + " new revision " + changedDoc, async t => {
      const read = deferred(), result = deferred(), writes = [];
      let reads = 0;
      const m = await boot({ handlers: {
        layout_get: () => ++reads === 1 ? seen() : read.p,
        layout_apply: args => {
          writes.push(clone(args));
          if (writes.length > 1 || source === "override") return { ...offlineLayout(), doc: clone(args.doc) };
          return result.p.then(() => {
            if (source === "conflict") throw { code: "layout_conflict", message: "Layout changed" };
            return null;
          });
        },
      } });
      t.after(() => m.panel.unmount());
      pushLayout(m, seen(), [{ id: B, online: true }]);
      up(m);
      if (source !== "override") button(m.root, "apply").click();
      const offline = offlineLayout();
      pushLayout(m, offline, [{ id: B, online: false }]);
      if (source === "override") {
        button(m.root, "override").click();
        button(m.root, "override").click();
      } else result.resolve();
      await tick();
      assert.equal(reads, 2);
      // layout_get captured a momentary reconnect which never became a
      // published online snapshot. The device is offline on both sides of it.
      const stale = seen();
      if (source === "verification") {
        stale.doc = clone(writes[0].doc);
        stale.routes = movedEdge();
      }
      if (changedDoc) stale.doc.sync = syncMetadata(7);
      pushLayout(m, clone(offline), [{ id: B, online: false }]);
      read.resolve(stale);
      await tick();
      const expectedWrites = Number(source !== "override");
      assert.equal(writes.length, expectedWrites);
      assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
      assert.equal(button(m.root, "undo").getAttribute("aria-disabled"), "false");
      assert.equal(button(m.root, "cancel").textContent, "Reload latest layout");
      assert.ok(button(m.root, "apply").hidden);
      button(m.root, "apply").click();
      assert.equal(writes.length, expectedWrites);
      button(m.root, "cancel").click();
      assert.deepEqual(drawn(m.root), []);
      assert.equal(m.panel.restartBlock(), null);
      assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "0");
      up(m);
      button(m.root, "apply").click();
      await tick();
      assert.equal(writes.length, expectedWrites + 1);
      assert.deepEqual(writes.at(-1).base_detected, offline.detected);
      assert.deepEqual(writes.at(-1).base, offline.doc);
    });
  }
}

test("an online snapshot can restore routes after a temporary layout conflict", async t => {
  let reads = 0;
  const m = await boot({ handlers: {
    layout_get: () => { reads++; return seen(); },
    layout_apply: () => { throw { code: "layout_conflict", message: "Layout changed" }; },
  } });
  t.after(() => m.panel.unmount());
  pushLayout(m, seen(), [{ id: B, online: true }]);
  up(m);
  button(m.root, "apply").click();
  pushLayout(m, offlineLayout(), [{ id: B, online: false }]);
  await tick();
  assert.equal(reads, 2);
  pushLayout(m, seen(), [{ id: B, online: true }]);
  assert.equal(button(m.root, "cancel").textContent, "Cancel");
  button(m.root, "cancel").click();
  assert.ok(drawn(m.root).length > 0);
});

test("unrelated state updates preserve a matching refetch during conflict recovery", async t => {
  const pending = deferred();
  let reads = 0;
  const m = await boot({ handlers: {
    layout_get: () => ++reads === 1 ? seen() : pending.p,
    layout_apply: () => { throw { code: "layout_conflict", message: "Layout changed" }; },
  } });
  t.after(() => m.panel.unmount());
  pushLayout(m, seen());
  up(m);
  button(m.root, "apply").click();
  await tick();
  assert.equal(reads, 2);
  pushLayout(m, seen(), [{ id: B, name: "New name", online: true }]);
  pending.resolve(offlineLayout());
  await tick();
  assert.equal(button(m.root, "cancel").textContent, "Reload latest layout");
  button(m.root, "cancel").click();
  assert.deepEqual(drawn(m.root), []);
});

test("conflict recovery never directs the user to a hidden Reload displays button", async t => {
  let reads = 0;
  const m = await boot({ handlers: {
    layout_get: () => ++reads === 1 ? seen() : { doc: null },
    layout_apply: () => { throw { code: "layout_conflict", message: "The layout changed." }; },
  } });
  t.after(() => m.panel.unmount());
  up(m);
  button(m.root, "apply").click();
  await tick();
  assert.ok(button(m.root, "retry-load").hidden);
  assert.doesNotMatch(statusText(m.root), /Select Reload displays/);
  assert.match(statusText(m.root), /draft/i);
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
});

test("an incomplete conflict cannot make the route preview look clear", async t => {
  const m = await boot({ reply: seen() });
  t.after(() => m.panel.unmount());
  up(m);
  await tick(DEBOUNCE);
  for (const conflict of [{ type: "overlap", a: ["self", "a"] }, { type: "monitor_resized", was: [100], now: [] }]) {
    const req = m.previews.at(-1).req;
    m.ipc.emit(m.ipc.EVENTS.layout_preview, { type: "layout_preview", req, routes: [], conflicts: [conflict] });
    const retry = button(m.root, "retry-preview");
    assert.ok(!retry.hidden);
    assert.ok(m.root.querySelector("[data-no-route]").hidden);
    retry.click();
    await new Promise(setImmediate);
    assert.notEqual(m.previews.at(-1).req, req);
  }
  emitPreview(m, m.previews.at(-1).req, movedEdge());
  assert.equal(drawn(m.root).length, 1);
  assert.deepEqual(m.applies, []);
});

test("a failed route registration is recoverable without moving or saving again", async t => {
  let attempts = 0, fail;
  const first = new Promise((_, reject) => { fail = reject; });
  const m = await boot({ reply: seen(), registration: () => ++attempts === 1 ? first : Promise.resolve() });
  t.after(() => m.panel.unmount());
  up(m);
  await tick(DEBOUNCE);
  fail(new Error("private IPC data"));
  await new Promise(setImmediate);
  assert.equal(m.previews.length, 0);
  const retry = button(m.root, "retry-preview");
  assert.ok(!retry.hidden);
  assert.doesNotMatch(m.root.textContent, /private IPC data/);
  retry.click();
  await new Promise(setImmediate);
  assert.equal(attempts, 2);
  assert.equal(m.previews.length, 1);
  emitPreview(m, m.previews[0].req, movedEdge());
  assert.equal(drawn(m.root).length, 1);
  assert.deepEqual(m.applies, []);
});

test("a missing layout can be reloaded in place and a late load error never replaces the active map", async t => {
  let calls = 0;
  const m = await boot({ handlers: { layout_get: () => {
    if (++calls === 1) throw new Error("Connection lost");
    return seen();
  } } });
  const reload = button(m.root, "retry-load");
  assert.equal(reload.hidden, false);
  assert.match(statusText(m.root), /Connection lost/);
  reload.click();
  reload.click();
  await tick();
  assert.equal(calls, 2);
  assert.equal(reload.hidden, true);
  assert.equal(cards(m.root).length, 2);
  m.panel.unmount();

  const late = deferred();
  const n = await boot({ handlers: { layout_get: () => late.p.then(() => { throw new Error("Stale"); }) } });
  t.after(() => n.panel.unmount());
  pushLayout(n, seen());
  up(n);
  late.resolve();
  await tick();
  assert.equal(button(n.root, "retry-load").hidden, true);
  assert.equal(card(n.root, "self", "a").getAttribute("data-y"), "-10");
  assert.deepEqual(n.notes, []);
  assert.match(draftText(n.root), /unsaved/i);
});

test("a layout change during replacement review still prevents saving incompatible screens", async t => {
  const original = seen();
  let current = original;
  const m = await boot({ handlers: { layout_get: () => clone(current) } });
  t.after(() => m.panel.unmount());
  up(m);
  const revised = seen();
  revised.doc.devices[1].x = 120;
  revised.routes = [];
  current = revised;
  pushLayout(m, revised);
  assert.equal(button(m.root, "apply").hidden, true);
  assert.equal(button(m.root, "override").hidden, false);
  button(m.root, "apply").click();
  button(m.root, "override").click();
  current = clone(revised);
  current.detected[0].monitors[0].w++;
  button(m.root, "override").click();
  await tick();
  assert.equal(m.applies.length, 0);
  assert.equal(button(m.root, "override").hidden, true);
  assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
  assert.match(statusText(m.root), /changed again/);
});

test("monitor identification only starts one operation at a time and preserves newer status", async t => {
  const done = deferred();
  const m = await boot({ reply: twoDevs(), handlers: { identify_monitors: () => done.p } });
  t.after(() => m.panel.unmount());
  const identify = button(m.root, "identify");
  identify.click();
  identify.click();
  assert.equal(m.ipc.calls().filter(c => c.cmd === "identify_monitors").length, 1);
  up(m);
  done.resolve({ count: 2 });
  await tick();
  assert.match(draftText(m.root), /unsaved/i);
  assert.equal(identify.hasAttribute("aria-disabled"), false);
});

for (const [field, temporary] of [["scale_milli", 1500], ["primary", false]]) {
  for (const device of [0, 1]) for (const timing of ["before", "after", "coalesced"]) {
    test(`reload verifies temporary display metadata ${field} on ${device} snapshot ${timing}`, async t => {
      const pending = deferred(), writes = [];
      const stable = seen(), brief = seen();
      brief.detected[device].monitors[0][field] = temporary;
      let reads = 0;
      const m = await boot({ handlers: {
        layout_get: () => ++reads === 2 ? pending.p : clone(stable),
        layout_apply: args => {
          writes.push(clone(args));
          if (writes.length === 1) throw { code: "layout_conflict", message: "Layout changed" };
          return { ...clone(stable), doc: clone(args.doc), routes: movedEdge() };
        },
      } });
      t.after(() => m.panel.unmount());
      const snapshot = () => pushLayout(m, clone(stable), [{ id: B, online: true }]);
      snapshot();
      up(m);
      button(m.root, "apply").click();
      await tick();
      if (timing === "before") snapshot();
      pending.resolve(brief);
      await tick();
      if (timing === "after") snapshot();
      assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
      assert.equal(writes.length, 1);
      assert.equal(button(m.root, "override").hidden, true);
      button(m.root, "cancel").click();
      await tick();
      assert.equal(m.panel.restartBlock(), null);
      assert.equal(writes.length, 1);
      up(m);
      button(m.root, "apply").click();
      await tick();
      assert.equal(writes.length, 2);
      assert.deepEqual(writes[1].base_detected, stable.detected);
      assert.deepEqual(writes[1].base, stable.doc);
      assert.equal(writes[1].doc.devices[0].y, -10);
    });
  }
}

for (const outcome of ["unavailable", "new revision", "no screen", "new scale", "closed"]) {
  test("a disputed monitor reload protects the current draft on " + outcome, async t => {
    const recheck = deferred(), writes = [], stable = seen(), brief = seen();
    brief.detected[1].monitors[0].scale_milli = 1500;
    let reads = 0;
    const m = await boot({ handlers: {
      layout_get: () => [clone(stable), clone(brief), recheck.p, clone(stable)][reads++],
      layout_apply: args => {
        writes.push(clone(args));
        if (writes.length === 1) throw { code: "layout_conflict", message: "Layout changed" };
        return { ...clone(stable), doc: clone(args.doc), routes: movedEdge() };
      },
    } });
    t.after(() => m.panel.unmount());
    pushLayout(m, clone(stable), [{ id: B, online: true }]);
    up(m);
    const apply = button(m.root, "apply"), reload = button(m.root, "cancel");
    apply.click();
    await tick();
    assert.equal(reload.textContent, "Reload latest layout");
    reload.click();
    reload.click();
    apply.click();
    assert.equal(reads, 3);
    assert.equal(writes.length, 1);
    assert.equal(reload.getAttribute("aria-busy"), "true");
    const updated = seen();
    if (outcome === "new revision") {
      updated.doc.sync = syncMetadata(9);
      pushLayout(m, clone(updated), [{ id: B, online: true }]);
    }
    if (outcome === "closed") m.panel.unmount();
    if (outcome === "new scale") updated.detected[1].monitors[0].scale_milli = 2000;
    if (outcome === "unavailable") recheck.reject(Error("Could not read the displays."));
    else recheck.resolve(outcome === "no screen" ? offlineLayout() : outcome === "new scale" ? updated : stable);
    await tick();
    assert.equal(writes.length, 1);
    if (outcome === "closed") return assert.equal(m.root.children.length, 0);
    assert.equal(reload.hasAttribute("aria-busy"), false);
    if (outcome !== "new scale") {
      assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
      assert.equal(button(m.root, "undo").getAttribute("aria-disabled"), "false");
      assert.equal(reload.textContent, "Reload latest layout");
      reload.click();
      await tick();
    }
    assert.equal(m.panel.restartBlock(), null);
    up(m);
    apply.click();
    await tick();
    assert.equal(writes.length, 2);
    assert.deepEqual(writes[1].base_detected, updated.detected);
    assert.deepEqual(writes[1].base, updated.doc);
  });
}

for (const [field, other] of [["scale_milli", 1500], ["primary", false]]) {
  for (const device of [0, 1]) for (const timing of ["later", "same session", "during reload"]) {
    test(`reload notices returning display metadata ${field} on ${device} ${timing}`, async t => {
      const stable = seen(), changed = seen(), recheck = deferred(), writes = [];
      changed.detected[device].monitors[0][field] = other;
      let reads = 0;
      const m = await boot({ handlers: {
        layout_get: () => {
          reads++;
          return reads === 2 ? clone(changed) : reads === 3 ? recheck.p : clone(stable);
        },
        layout_apply: args => {
          writes.push(clone(args));
          if (writes.length === 1) throw { code: "layout_conflict", message: "Layout changed" };
          return { ...clone(stable), doc: clone(args.doc), routes: movedEdge() };
        },
      } });
      t.after(() => m.panel.unmount());
      const snapshot = session => pushLayout(m, clone(stable), [{ id: B, online: true, session }]);
      snapshot("first");
      up(m);
      const apply = button(m.root, "apply"), reload = button(m.root, "cancel");
      apply.click();
      await tick();
      assert.equal(writes.length, 1);
      assert.equal(reload.textContent, "Reload latest layout");
      reload.click();
      await tick();
      assert.equal(reads, 3);
      if (timing === "during reload") snapshot("second");
      recheck.resolve(clone(changed));
      await tick();
      const session = timing === "same session" ? "first" : "second";
      if (timing !== "during reload") snapshot(session);
      if (timing === "during reload") {
        assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10", "a reconnect invalidates the stale read without discarding the draft");
      } else {
        assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "0");
        up(m);
      }
      snapshot(session);
      assert.equal(writes.length, 1);
      apply.click();
      await tick();
      assert.equal(writes.length, 2);
      assert.deepEqual(writes[1].base_detected, stable.detected);
      assert.deepEqual(writes[1].base, stable.doc);
      assert.equal(writes[1].doc.devices[0].y, -10);
    });
  }
}

for (const [field, changedTo] of [["scale_milli", 1500], ["primary", false]]) {
  for (const device of [0, 1]) for (const repeats of [1, 4]) {
    test(`reload keeps the draft when displays return during a same-session read ${field} on ${device} x${repeats}`, async t => {
      const stable = seen(), changed = seen(), held = deferred(), writes = [];
      changed.detected[device].monitors[0][field] = changedTo;
      let reads = 0;
      const m = await boot({ handlers: {
        layout_get() {
          reads++;
          return reads === 2 ? clone(changed) : reads === 3 ? held.p : clone(stable);
        },
        layout_apply(args) {
          writes.push(clone(args));
          if (writes.length === 1) throw { code: "layout_conflict", message: "Layout changed" };
          return { ...clone(stable), doc: clone(args.doc), routes: movedEdge() };
        },
      } });
      t.after(() => m.panel.unmount());
      const report = () => pushLayout(m, clone(stable), [{ id: B, online: true, session: "8" }]);
      report();
      up(m);
      const apply = button(m.root, "apply"), reload = button(m.root, "cancel");
      apply.click();
      await tick();
      assert.equal(reload.textContent, "Reload latest layout");
      reload.click();
      await tick();
      assert.equal(reads, 3);
      for (let i = 0; i < repeats; i++) report();
      held.resolve(clone(changed));
      await tick();
      assert.equal(writes.length, 1);
      assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
      assert.match(statusText(m.root), /draft.*preserved/i);
      assert.ok(button(m.root, "override").hidden);
      apply.click();
      await tick();
      assert.equal(writes.length, 2);
      assert.deepEqual(writes[1].base_detected, stable.detected);
      assert.deepEqual(writes[1].base, stable.doc);
      assert.equal(writes[1].doc.devices[0].y, -10);
      assert.equal(m.panel.restartBlock(), null);
    });
  }
}

for (const outcome of ["saved", "late reply", "state event", "read error", "check again", "keep editing", "changed", "unmount"]) {
  test("a missing layout reply can be checked without resubmitting " + outcome, async t => {
    const old = seen(), result = deferred(), held = deferred(), writes = [];
    const settle = () => new Promise(resolve => setImmediate(resolve));
    let reads = 0;
    const saved = () => ({ ...clone(old), doc: clone(writes[0].doc), routes: movedEdge() });
    const m = await boot({ handlers: {
      layout_apply(args) {
        writes.push(clone(args));
        return result.p;
      },
      layout_get() {
        reads++;
        if (reads === 1) return clone(old);
        if (reads > 2 || outcome === "saved") return saved();
        if (outcome === "read error") throw Error("private path");
        if (outcome === "changed") {
          const newer = clone(old);
          newer.detected[1].monitors[0].scale_milli = 1500;
          return newer;
        }
        if (outcome === "check again") return clone(old);
        return held.p;
      },
    } });
    t.after(() => m.panel.unmount());
    t.mock.timers.enable({ apis: ["setTimeout"] });
    up(m);
    const apply = button(m.root, "apply"), cancel = button(m.root, "cancel");
    apply.click();
    t.mock.timers.tick(4800);
    await settle();
    assert.equal(reads, 1);
    assert.equal(writes.length, 1);
    t.mock.timers.tick(250);
    await settle();
    assert.equal(reads, 2);
    assert.equal(writes.length, 1);
    if (outcome === "changed") {
      assert.equal(cancel.textContent, "Reload latest layout");
      assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
      assert.match(statusText(m.root), /draft.*preserved/i);
      assert.ok(button(m.root, "override").hidden);
      return;
    }
    if (outcome !== "saved") {
      assert.equal(apply.textContent, "Check saved layout");
      assert.equal(cancel.textContent, "Keep editing");
      assert.doesNotMatch(statusText(m.root), /private path/);
      if (outcome === "unmount") {
        m.panel.unmount();
        held.resolve(saved());
        result.reject(new Error("late private error"));
        await settle();
        assert.equal(m.root.children.length, 0);
        assert.deepEqual(m.notes, []);
        return;
      }
      if (outcome === "keep editing") {
        cancel.click();
        await settle();
        assert.match(statusText(m.root), /may still.*(finish|apply)/i);
        assert.match(m.panel.restartBlock(), /Apply or cancel/);
        up(m);
        held.resolve(saved());
        result.resolve(saved());
        await settle();
        assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-20");
        assert.equal(writes.length, 1);
        assert.equal(button(m.root, "undo").getAttribute("aria-disabled"), "false");
        return;
      }
      apply.click();
      apply.click();
      if (outcome === "read error" || outcome === "check again") {
        await settle();
        assert.equal(reads, 3, "one manual check");
      } else {
        assert.equal(reads, 2, "the automatic check is still pending");
        if (outcome === "late reply") result.resolve(saved());
        if (outcome === "state event") pushLayout(m, saved());
        await settle();
      }
    }
    assert.equal(writes.length, 1);
    assert.equal(m.panel.restartBlock(), null);
    assert.equal(apply.textContent, "Apply");
    assert.equal(apply.getAttribute("aria-disabled"), "true");
    assert.ok(!apply.hasAttribute("aria-busy"));
    assert.match(statusText(m.root), /applied/);
    held.resolve(old);
    result.reject(new Error("late private error"));
    t.mock.timers.tick(10000);
    await settle();
    assert.equal(writes.length, 1);
    assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
    assert.match(statusText(m.root), /applied/);
    assert.deepEqual(m.notes, []);
  });
}

test("a missing identification reply never blocks another deliberate request or covers later edits", async t => {
  const old = deferred();
  let calls = 0;
  const m = await boot({ reply: seen(), handlers: {
    identify_monitors: () => ++calls === 1 ? old.p : { count: 2 },
  } });
  t.after(() => m.panel.unmount());
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const identify = button(m.root, "identify");
  identify.click();
  identify.click();
  assert.equal(calls, 1);
  t.mock.timers.tick(8050);
  await new Promise(resolve => setImmediate(resolve));
  assert.ok(!identify.hasAttribute("aria-busy"));
  assert.match(statusText(m.root), /could not confirm.*numbers/i);
  identify.click();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(calls, 2);
  assert.match(statusText(m.root), /2 monitors/);
  up(m);
  old.reject(new Error("a failure from the old request"));
  await new Promise(resolve => setImmediate(resolve));
  assert.match(draftText(m.root), /unsaved/i);
  assert.deepEqual(m.notes, []);
});

for (const confirmed of [true, false]) {
  test("a delayed incomplete layout receipt shares the in-flight verification " + confirmed, async t => {
    const start = seen(), result = deferred(), verification = deferred(), writes = [];
    let reads = 0;
    const m = await boot({ handlers: {
      layout_get: () => ++reads === 1 ? clone(start) : verification.p,
      layout_apply(args) { writes.push(clone(args)); return result.p; },
    } });
    t.after(() => m.panel.unmount());
    t.mock.timers.enable({ apis: ["setTimeout"] });
    up(m);
    const apply = button(m.root, "apply");
    apply.click();
    t.mock.timers.tick(5050);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(reads, 2);
    result.resolve({ routes: [] });
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(reads, 2);
    assert.equal(apply.getAttribute("aria-busy"), "true");
    assert.equal(writes.length, 1);
    const saved = confirmed ? { ...start, doc: writes[0].doc, routes: movedEdge() } : start;
    verification.resolve(clone(saved));
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(reads, 2);
    assert.equal(writes.length, 1);
    assert.ok(!apply.hasAttribute("aria-busy"));
    assert.match(statusText(m.root), confirmed ? /applied/ : /could not confirm/i);
    assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
  });
}

for (const [field, target, device] of [["scale_milli", 1500, 0], ["primary", false, 1]]) {
  for (const failure of ["rejected", "timeout", "incomplete"]) {
    for (const report of ["during", "after", "new session"]) {
      test(`failed display reload keeps edits when the original screens return ${field} ${failure} ${report}`, async t => {
        const stable = seen(), temporary = seen(), held = deferred(), writes = [];
        temporary.detected[device].monitors[0][field] = target;
        let reads = 0;
        const m = await boot({ handlers: {
          layout_get: () => [clone(stable), clone(temporary), held.p][reads++],
          layout_apply(args) {
            writes.push(clone(args));
            if (writes.length === 1) throw { code: "layout_conflict", message: "Layout changed" };
            return { ...clone(stable), doc: clone(args.doc), routes: movedEdge() };
          },
        } });
        t.after(() => m.panel.unmount());
        const send = session => pushLayout(m, clone(stable), [{ id: B, online: true, session }]);
        const settle = () => new Promise(resolve => setImmediate(resolve));
        send("8");
        up(m);
        const apply = button(m.root, "apply"), reload = button(m.root, "cancel");
        apply.click();
        await tick();
        assert.equal(reload.textContent, "Reload latest layout");
        t.mock.timers.enable({ apis: ["setTimeout"] });
        reload.click();
        assert.equal(reads, 3);
        if (report !== "after") send("8");
        if (failure === "timeout") t.mock.timers.tick(8050);
        else if (failure === "incomplete") held.resolve({ doc: clone(stable.doc) });
        else held.reject(new Error("Display list unavailable"));
        await settle();
        if (report === "after") assert.match(statusText(m.root), /could not confirm/i);
        if (report !== "during") send(report === "new session" ? "9" : "8");
        if (failure === "timeout") {
          held.resolve(clone(temporary));
          await settle();
        }
        assert.equal(card(m.root, "self", "a").getAttribute("data-y"), "-10");
        assert.equal(button(m.root, "undo").getAttribute("aria-disabled"), "false");
        assert.equal(writes.length, 1);
        assert.equal(reload.textContent, "Cancel");
        assert.equal(apply.hidden, false);
        assert.equal(apply.getAttribute("aria-disabled"), "false");
        assert.ok(button(m.root, "override").hidden);
        assert.match(statusText(m.root) + draftText(m.root), /preserved|unsaved/i);
        apply.click();
        await settle();
        assert.equal(writes.length, 2);
        assert.deepEqual(writes[1].base_detected, stable.detected);
        assert.deepEqual(writes[1].base, stable.doc);
        assert.equal(writes[1].doc.devices[0].y, -10);
        assert.equal(m.panel.restartBlock(), null);
      });
    }
  }
}
