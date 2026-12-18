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
async function boot({ reply, state = null, answer = null, apply = null, handlers: extra = {} }) {
  const env = await setupFake();
  const { ipc } = env;
  const previews = [], applies = [];
  const handlers = {
    ...env.fake.handlers,
    layout_get: () => clone(reply),
    layout_apply: (a) => { applies.push(clone(a)); return clone(apply ?? { doc: a.doc, routes: [], conflicts: [] }); },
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
  const applyAnswer = { doc: fx.doc, routes: [], conflicts: [{ type: "monitor_unplaced", monitor: [peerId, "b"] }] };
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
    { device: a.device, monitors: [a.monitors[0], { ...a.monitors[0], id: "cadangan" }] },
    { device: b.device, monitors: b.monitors },
  ];
  const m = await boot({ reply: r });
  assert.equal(card(m.root, "self", "a").querySelector("strong").textContent, "Monitor 1");
  assert.equal(card(m.root, B, "b").querySelector("strong").textContent, "Monitor 3");
  const state = clone(readRawFixtures().state);
  state.layout = { ...r, detected: [{ ...r.detected[0], monitors: [a.monitors[0]] }, r.detected[1]] };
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
  reply.detected = [{ device: "self", monitors: local.monitors }];
  reply.routes = [];
  const state = { ...readRawFixtures().state, layout: reply, roster: [],
    peers: [{ id: offline.device, name: "MacBook Pro", online: false, monitors: [] }] };
  const m = await boot({ reply, state });
  t.after(() => m.panel.unmount());
  const stale = () => card(m.root, old.device, old.monitors[0].id);
  const remove = () => button(m.root, "remove-display");
  const offlineCard = card(m.root, offline.device, "b");
  assert.match(offlineCard.getAttribute("aria-label"), /Monitor 2, MacBook Pro, offline/);
  assert.match(stale().getAttribute("aria-label"), /Monitor 3, Saved computer, not detected/);
  assert.doesNotMatch(stale().getAttribute("data-tooltip"), /hardware|cccccccc/);
  assert.equal(m.root.querySelectorAll('[data-action="remove-display"]').length, 1);
  remove().click();
  assert.equal(stale(), undefined);
  assert.equal(m.applies.length, 0);
  assert.match(statusText(m.root), /Cancel to restore/);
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
  reply.detected = [{ device: "self", monitors: local.monitors }];
  const state = { ...readRawFixtures().state, layout: reply, peers: [], roster: [{id: other.device, name: "Studio"}] };
  const m = await boot({ reply, state });
  t.after(() => m.panel.unmount());
  assert.equal(button(m.root, "remove-display"), null);
  m.panel.update({ ...state, roster: [] });
  const stale = button(m.root, "remove-display");
  assert.ok(stale);
  m.panel.update({ ...state, roster: [], layout: { ...reply, detected: [...reply.detected, other] } });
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
  r.detected = r.doc.devices.map(({ device, monitors }) => ({ device, monitors }));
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
  assert.match(local.getAttribute("aria-label"), /This computer.*Receiving input/);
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
  reply.detected = [local, remote].map(({ device, monitors }) => ({ device, monitors }));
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
const deferred = () => { let resolve; const p = new Promise((r) => { resolve = r; }); return { p, resolve }; };

function firstPair() {
  const layout = twoDevs();
  const [local, peer] = layout.doc.devices;
  // Non-zero device and monitor offsets, different sizes and a custom vertical alignment.
  Object.assign(local, { x: 100, y: -15, monitors: [{ id: "a", x: -85, y: 20, w: 101, h: 80 }] });
  Object.assign(peer, { x: 109, y: 45, monitors: [{ id: "b", x: 7, y: -20, w: 60, h: 51 }] });
  layout.routes[0].start = 25;
  layout.routes[0].end = 76;
  layout.detected = layout.doc.devices.map(({ device, monitors }) => ({ device, monitors: clone(monitors) }));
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

test("quick placement requires a confirmed online pair with two unambiguous detected screens", async t => {
  const state = firstPair();
  const m = await boot({ reply: state.layout, state });
  t.after(() => m.panel.unmount());
  const left = button(m.root, "position-left");
  for (const change of [
    s => { s.peers = []; },
    s => { s.peers[0].online = false; },
    s => { s.peers[0].pending_pair = true; },
    s => { s.layout.detected.pop(); },
    s => { s.layout.detected[1].monitors.push({ id: "extra", x: 60, y: 0, w: 200, h: 100 }); },
    s => { s.layout.detected[0].monitors[0].id = "changed"; },
    s => { s.layout.doc.unplaced.push("offline"); },
    s => { s.layout.doc.unplaced_monitors.push({ device: B, id: "old" }); },
    s => { s.layout.conflicts.push({ type: "device_unplaced", device: "other" }); },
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
  emitPreview(m, m.previews.at(-1).req, twoDevs().routes);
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
  emitPreview(m, m.previews.at(-1).req, twoDevs().routes);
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
  const m = await boot({ reply: twoDevs(), apply: { ...twoDevs(), conflicts: [] } });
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
  emitPreview(m, m.previews[0].req, twoDevs().routes);
  assert.deepEqual(drawn(m.root), [], "rute pratinjau tidak digambar saat sibuk");
  done.resolve();
  await tick();
  m.panel.unmount();
});

test("dokumen yang sudah bentrok: Terapkan tidak memanggil layout_apply", async () => {
  const r = twoDevs();
  r.doc.devices[1].x = 50;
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
const DISPLAYS_CHANGED = "Layout changed on this or another device. Your draft is preserved. Reload the latest layout or replace it with your draft.";
const mon = (id, x = 0, w = 100) => ({ id, x, y: 0, w, h: 100 });
/** twoDevs dengan detected terisi. */
const seen = () => ({ ...twoDevs(), detected: [{ device: "self", monitors: [mon("a")] }, { device: B, monitors: [mon("b")] }] });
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
  next.detected[1].monitors.push(mon("b2", 100));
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
  assert.equal(statusText(m.root), "Changes are unsaved.");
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
  r.detected = [{ device: P, monitors: [{ id: "p1", x: 0, y: 0, w: 10, h: 10 }] }];
  const got = deferred();
  const m = await boot({ reply: r, handlers: { layout_get: () => got.p } });
  const st = clone(readRawFixtures().state);
  st.layout = { ...clone(r), detected: undefined };
  m.panel.update(st); // susunan dari state, tanpa detected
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
  r.detected = [{ device: P, monitors: [{ id: "p", x: 0, y: 0, w: 10, h: 10 }] }];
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
    emitPreview(m, m.previews.at(-1).req, twoDevs().routes);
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
  r.detected = [{ device: P, monitors: [{ id: "p", x: 0, y: 0, w: 10, h: 10 }] }, { device: B, monitors: [{ id: "b2", x: 100, y: 0, w: 10, h: 10 }] }];
  return r;
};
const placeBtn = (root, sel) => root.querySelector(sel)?.querySelector("button");
const stateNoLayout = () => { const st = clone(readRawFixtures().state); delete st.layout; return st; };

test("fokus tombol Tempatkan bertahan setelah event layout_preview", () => withFocus(async () => {
  const m = await boot({ reply: withUnplaced() });
  up(m);
  await tick(DEBOUNCE);
  placeBtn(m.root, "[data-unplaced-device]").focus();
  emitPreview(m, m.previews.at(-1).req, twoDevs().routes);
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
      unplaced: ["peer-b"],
      unplaced_monitors: [],
      sync: { revision: 3, updated_at_ms: 1700000000000, origin: "self", auto: true },
    },
    detected: [
      { device: "self", monitors: [{ id: "m0", x: 0, y: 0, w: 1920, h: 1080 }] },
      { device: "peer-b", monitors: [{ id: "m1", x: 0, y: 0, w: 1280, h: 720 }] },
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
  assert.doesNotMatch(statusText(m.root), /sync|all devices/i);

  button(m.root, "apply").click();
  await tick();
  assert.equal(m.applies.length, 1);
  assert.equal(m.applies[0].doc.devices.length, 2);
  m.panel.unmount();
});

test("layout revision does not imply delivery to offline or unsupported peers", async () => {
  const fx = fixtures.find((f) => f.name === "dua-perangkat-kiri-kanan");
  const reply = { doc: { ...fx.doc, sync: { revision: 2, auto: false } }, detected: toDetected(fx), routes: [], conflicts: [] };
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
    detected: [{ device: "self", monitors: [{ id: "m0", x: 0, y: 0, w: 1920, h: 1080 }] }],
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

  reply.detected.push({ device: B, monitors: [{ id: "baru", x: 0, y: 0, w: 1920, h: 1080 }] });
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
        { device: "peer-b", x: 1920, y: 180, monitors: [{ id: "m1", x: 0, y: 0, w: 1280, h: 720 }] },
      ],
      unplaced: [],
      unplaced_monitors: [],
      sync: { revision: 4, updated_at_ms: 1700000000000, origin: "self", auto: true },
    },
    detected: [
      { device: "self", monitors: [{ id: "m0", x: 0, y: 0, w: 1920, h: 1080 }] },
      { device: "peer-b", monitors: [{ id: "m1", x: 0, y: 0, w: 1280, h: 720 }] },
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
  assert.equal(statusText(m.root), "Changes are unsaved.");
  key(card(m.root, "self", "a"), "ArrowDown");
  assert.equal(statusText(m.root), "Restored the saved layout.");
  assert.equal(button(m.root, "apply").getAttribute("aria-disabled"), "true");
  m.panel.unmount();
});

test("CAS retains the first base through conflict and confirms replacement on the latest", async () => {
  const original = seen();
  const incoming = seen();
  incoming.doc.sync = { rev: 1 };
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
  pushLayout(m, incoming);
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

test("monitor-only update retains the original topology and rechecks before overriding", async () => {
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
  button(m.root, "apply").click();
  await tick();
  button(m.root, "override").click();
  button(m.root, "override").click();
  await tick();
  assert.equal(m.ipc.calls().filter(c => c.cmd === "layout_apply").length, 1);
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
  assert.match(badge.textContent, /draft/i);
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
