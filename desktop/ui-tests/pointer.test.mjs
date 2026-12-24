// Tes pointer/keyboard panel layout. Memetakan SATU PER SATU desktop/ui-tests/legacy/pointer.test.js
// ke panel baru; kasus safeSnap legacy (geometry.test.js) dipetakan ke snap di geometry.test.mjs milik Sonnet-G.
import test from "node:test";
import assert from "node:assert/strict";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { UI_DIR, Element, createDocument, setupFake } from "./harness.mjs";

const clone = (v) => JSON.parse(JSON.stringify(v));
const tick = (ms = 0) => new Promise((r) => setTimeout(r, ms));
const B = "b".repeat(64);
// Perangkat self punya dua monitor (kelompok) seperti "PC utama" legacy; B terpisah jauh.
// Batas gabungan 600x328 -> dengan viewport 916x508 skala tepat 1, dengan 466x262 skala tepat 0.5.
const reply = () => ({
  doc: { version: 2, devices: [
    { device: "self", x: 0, y: 0, monitors: [{ id: "a1", x: 0, y: 0, w: 200, h: 112 }, { id: "a2", x: 200, y: -28, w: 140, h: 140 }] },
    { device: B, x: 440, y: 200, monitors: [{ id: "b1", x: 0, y: 0, w: 160, h: 100 }] },
  ], unplaced: [], unplaced_monitors: [] },
  detected: [], routes: [], conflicts: [],
});

async function boot(viewport = { w: 916, h: 508 }) {
  const env = await setupFake();
  const previews = [];
  env.ipc.useFake({ state: env.raw.state, handlers: { layout_get: reply, layout_preview: (a) => { previews.push(clone(a)); } } });
  const doc = createDocument(["layout"]);
  const root = doc.querySelector('[data-panel="layout"]');
  const mod = await import(pathToFileURL(path.join(UI_DIR, "panels", "layout.js")).href);
  const panel = mod.mount(root, { ipc: env.ipc, state: env.state, on_file_drop() { return () => {}; }, notify() {} });
  await tick();
  const map = root.querySelector("[data-map]");
  Object.assign(map, { clientWidth: viewport.w, clientHeight: viewport.h, capture: null,
    setPointerCapture(id) { this.capture = id; },
    hasPointerCapture(id) { return this.capture === id; },
    releasePointerCapture(id) { if (this.capture === id) this.capture = null; } });
  const card = (dev, mon) => root.querySelectorAll("[data-device]").find((c) => c.getAttribute("data-device") === dev && c.getAttribute("data-monitor") === mon);
  const pos = (dev, mon) => [Number(card(dev, mon).getAttribute("data-x")), Number(card(dev, mon).getAttribute("data-y"))];
  const ev = (id, x = 0, y = 0) => ({ pointerId: id, clientX: x, clientY: y, button: 0, preventDefault() {} });
  return { doc, root, panel, map, previews, card, pos, ev, down: (id, dev = "self", mon = "a1", x = 0, y = 0) => card(dev, mon).dispatch("pointerdown", ev(id, x, y)),
    esc: () => doc.dispatch("keydown", { key: "Escape", preventDefault() {} }),
    cancel: () => root.querySelector('[data-action="cancel"]').click() };
}

// legacy: pointerdown(1), pointerdown(2), move(2,30), up(2) -> draft x tetap 100, drag.pointerId 1;
//         move(1,30) -> x 130. Di sini: x 0 -> 0 -> 30, dan seluruh kelompok ikut.
test("dua pointer: hanya pointer pertama memiliki drag; pointerup pointer lain diabaikan", async () => {
  const m = await boot();
  m.down(1);
  m.down(2);
  m.map.dispatch("pointermove", m.ev(2, 30));
  m.map.dispatch("pointerup", m.ev(2));
  assert.deepEqual(m.pos("self", "a1"), [0, 0]);
  assert.equal(m.map.capture, 1, "drag masih dimiliki pointer 1");
  m.map.dispatch("pointermove", m.ev(1, 30));
  assert.deepEqual(m.pos("self", "a1"), [30, 0]);
  assert.deepEqual(m.pos("self", "a2"), [230, -28], "monitor kedua satu perangkat ikut bergerak");
  m.panel.unmount();
});

// legacy: keydown Escape -> draft kembali 100, capture null.
test("Escape membatalkan drag dan mengembalikan posisi", async () => {
  const m = await boot();
  m.down(1);
  m.map.dispatch("pointermove", m.ev(1, 30));
  assert.deepEqual(m.pos("self", "a1"), [30, 0]);
  m.esc();
  assert.deepEqual(m.pos("self", "a1"), [0, 0]);
  assert.equal(m.map.capture, null);
  m.map.dispatch("pointermove", m.ev(1, 60)); // drag sudah berakhir
  assert.deepEqual(m.pos("self", "a1"), [0, 0]);
  m.panel.unmount();
});

// legacy: pointerdown(3), move(3,30), lostpointercapture(3) -> draft 100, drag null.
test("lostpointercapture mengakhiri drag dan mengembalikan posisi", async () => {
  const m = await boot();
  m.down(3);
  m.map.dispatch("pointermove", m.ev(3, 30));
  m.map.dispatch("lostpointercapture", m.ev(3));
  assert.deepEqual(m.pos("self", "a1"), [0, 0]);
  m.map.dispatch("pointermove", m.ev(3, 50));
  assert.deepEqual(m.pos("self", "a1"), [0, 0], "drag null");
  m.panel.unmount();
});

// legacy: pointerdown(4), move(4,30), klik #cancel -> draft 100, drag null, capture null.
test("tombol Batal mengakhiri drag dan mengembalikan posisi", async () => {
  const m = await boot();
  m.down(4);
  m.map.dispatch("pointermove", m.ev(4, 30));
  m.cancel();
  assert.deepEqual(m.pos("self", "a1"), [0, 0]);
  assert.equal(m.map.capture, null);
  m.map.dispatch("pointermove", m.ev(4, 50));
  assert.deepEqual(m.pos("self", "a1"), [0, 0]);
  m.panel.unmount();
});

// Tambahan di luar legacy: pointercancel membatalkan, pointerup menetapkan dan memicu pratinjau.
test("pointercancel membatalkan; pointerup menetapkan lalu satu pratinjau", async () => {
  const m = await boot();
  m.down(5);
  m.map.dispatch("pointermove", m.ev(5, 30));
  m.map.dispatch("pointercancel", m.ev(5));
  assert.deepEqual(m.pos("self", "a1"), [0, 0]);
  m.down(6);
  m.map.dispatch("pointermove", m.ev(6, 30));
  m.map.dispatch("pointermove", m.ev(6, 40));
  m.map.dispatch("pointerup", m.ev(6));
  assert.deepEqual(m.pos("self", "a1"), [40, 0]);
  assert.equal(m.map.capture, null);
  await tick(140);
  assert.equal(m.previews.length, 1, "digabung oleh tunda 100 ms");
  assert.deepEqual(m.previews[0].doc.devices[0].x, 40);
  m.panel.unmount();
});

test("benturan saat drag: lepas kembali ke posisi draf valid terakhir", async () => {
  const m = await boot();
  m.down(7);
  m.map.dispatch("pointermove", m.ev(7, 30, 0)); // valid
  m.map.dispatch("pointermove", m.ev(7, 150, 200)); // menabrak b1
  assert.match(m.root.querySelector("[data-status]").textContent, /overlap/);
  m.map.dispatch("pointerup", m.ev(7));
  assert.deepEqual(m.pos("self", "a1"), [30, 0]);
  m.panel.unmount();
});

test("tombol non-utama dan pointerdown saat drag lain diabaikan", async () => {
  const m = await boot();
  m.card("self", "a1").dispatch("pointerdown", { ...m.ev(8), button: 2 });
  m.map.dispatch("pointermove", m.ev(8, 30));
  assert.deepEqual(m.pos("self", "a1"), [0, 0]);
  m.panel.unmount();
});

test("drag kelompok dengan skala 0,5: delta view 40 px = 80 piksel logis, semua monitor bergerak sama", async () => {
  const m = await boot({ w: 466, h: 262 });
  m.down(1, "self", "a2");
  m.map.dispatch("pointermove", m.ev(1, 40, 0));
  m.map.dispatch("pointerup", m.ev(1));
  assert.deepEqual(m.pos("self", "a1"), [80, 0]);
  assert.deepEqual(m.pos("self", "a2"), [280, -28]);
  assert.deepEqual(m.pos(B, "b1"), [440, 200], "perangkat lain tidak bergerak");
  m.panel.unmount();
});

test("snap ke tepi memakai ambang logis (10 px view / skala)", async () => {
  const m = await boot({ w: 466, h: 262 }); // skala 0,5 -> ambang 20 logis
    m.down(1);
  m.map.dispatch("pointermove", m.ev(1, 15, 100)); // dx=30 logis, dy=200 logis; tepi kanan a2 = 370 vs kiri b1 440 (70): tanpa snap
  assert.deepEqual(m.pos("self", "a1"), [30, 200]);
  m.map.dispatch("pointermove", m.ev(1, 45, 100)); // dx=90: tepi kanan a2 = 430, B kiri 440 -> selisih 10 <= 20 -> menempel
  assert.deepEqual(m.pos("self", "a2"), [300, 172], "tepi kanan a2 menempel tepi kiri b1");
  m.panel.unmount();
});

test("panah menggeser 10 piksel logis, Shift+panah 100, seluruh perangkat ikut", async () => {
  const m = await boot();
  const k = (dev, mon, key, extra) => m.card(dev, mon).dispatch("keydown", { key, preventDefault() {}, ...extra });
  k("self", "a1", "ArrowRight");
  assert.deepEqual(m.pos("self", "a1"), [10, 0]);
  assert.deepEqual(m.pos("self", "a2"), [210, -28]);
  k("self", "a2", "ArrowDown", { shiftKey: true });
  assert.deepEqual(m.pos("self", "a1"), [10, 100]);
  k("self", "a1", "ArrowLeft");
  k("self", "a1", "ArrowUp");
  assert.deepEqual(m.pos("self", "a1"), [0, 90]);
  k("self", "a1", "x"); // tombol lain diabaikan
  assert.deepEqual(m.pos("self", "a1"), [0, 90]);
  m.panel.unmount();
});

test("klik 0px tanpa gerak adalah no-op dan mempertahankan fokus monitor yang diklik", async () => {
  const proto = Element.prototype;
  const had = Object.hasOwn(proto, "focus");
  proto.focus = function () { this.ownerDocument.activeElement = this; };
  try {
    const m = await boot();
    m.down(1, "self", "a2", 50, 50);
    m.map.dispatch("pointerup", m.ev(1, 50, 50));
    await tick(140);
    assert.equal(m.previews.length, 0, "klik 0px tidak memicu pratinjau");
    assert.equal(m.map.capture, null);
    assert.equal(m.doc.activeElement, m.card("self", "a2"), "fokus kembali ke monitor yang diklik");
    m.panel.unmount();
  } finally {
    if (!had) delete proto.focus;
  }
});

test("Escape selama drag memulihkan rute pra-drag dan fokus drag.monitor", async () => {
  const proto = Element.prototype;
  const had = Object.hasOwn(proto, "focus");
  proto.focus = function () { this.ownerDocument.activeElement = this; };
  try {
    const m = await boot();
    const layout = reply();
    Object.assign(layout.doc.devices[1], { x: 340, y: 0 });
    layout.routes = [{ from: ["self", "a2"], to: [B, "b1"], side: "right", start: 0, end: 100 }];
    m.panel.update({ layout });
    assert.equal(m.root.querySelectorAll("[data-route]").length, 1);
    m.down(1, "self", "a2");
    m.map.dispatch("pointermove", m.ev(1, 30, 0));
    assert.equal(m.root.querySelectorAll("[data-route]").length, 0);
    m.esc();
    assert.equal(m.root.querySelectorAll("[data-route]").length, 1, "rute pra-drag dipulihkan");
    assert.equal(m.doc.activeElement, m.card("self", "a2"), "fokus kembali ke monitor yang diseret");
    m.panel.unmount();
  } finally {
    if (!had) delete proto.focus;
  }
});
