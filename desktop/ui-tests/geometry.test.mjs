// Tes lib/geometry.js. Memetakan SATU PER SATU desktop/ui-tests/legacy/geometry.test.js;
// `pc` legacy -> `device`. Kasus `contacts` legacy tidak dipetakan: rute kini hanya dari backend.
import test from "node:test";
import assert from "node:assert/strict";
import * as g from "../ui/lib/geometry.js";

const a = { device: "a", id: 1, x: 0, y: 0, w: 100, h: 100 };
const b = { device: "b", id: 1, x: 100, y: 50, w: 100, h: 100 };

test("legacy contacts(...) -> tidak ada fungsi kontak/rute antar-perangkat", () => {
  for (const name of Object.keys(g)) assert.doesNotMatch(name, /contact|segment|route/i);
});

test("legacy collisions: x 99 bentrok, tepi bersentuhan tidak", () => {
  assert.equal(g.collisions([a, { ...b, x: 99 }]), true);
  assert.equal(g.collisions([a, b]), false);
});

test("collisions: monitor satu perangkat boleh bertumpuk (cermin)", () => {
  assert.equal(g.collisions([a, { ...a, id: 2 }]), false);
  assert.equal(g.collisions([a, { ...a, device: "b" }]), true);
});

test("legacy snap(pair, 'b'): kelompok b menempel ke a (x 107 -> 100, 207 -> 200)", () => {
  const pair = [{ ...a }, { ...b, x: 107 }, { device: "b", id: 2, x: 207, y: 50, w: 50, h: 100 }];
  const s = g.snap(pair, "b", 10);
  assert.deepEqual(s, { dx: -7, dy: 0 });
  const moved = g.moveDevice(pair, "b", s.dx, s.dy);
  assert.equal(moved[1].x, 100);
  assert.equal(moved[2].x, 200);
  assert.equal(pair[1].x, 107, "masukan tidak dimutasi");
});

test("snap: di luar ambang atau tanpa tumpang sumbu -> {0,0}", () => {
  assert.deepEqual(g.snap([a, { ...b, x: 120 }], "b", 10), { dx: 0, dy: 0 });
  assert.deepEqual(g.snap([a, { ...b, x: 105, y: 300 }], "b", 10), { dx: 0, dy: 0 });
  assert.deepEqual(g.snap([a, { ...b, x: 0, y: 104 }], "b", 10), { dx: 0, dy: -4 });
});

test("legacy safeSnap boundary (kini snap): batas kanvas 900x500 dibuang, snap tetap jalan", () => {
  const boundary = [
    { device: "a", id: 1, x: 0, y: 0, w: 10, h: 10 },
    { device: "a", id: 2, x: 890, y: 0, w: 10, h: 10 },
    { device: "b", id: 1, x: 15, y: 0, w: 10, h: 10 },
  ];
  assert.deepEqual(g.snap(boundary, "a", 10), { dx: 5, dy: 0 });
});

test("legacy safeSnap blocked (kini snap): susunan tetap (a2 sudah menempel c)", () => {
  const blocked = [
    { device: "a", id: 1, x: 0, y: 0, w: 10, h: 10 },
    { device: "a", id: 2, x: 0, y: 20, w: 10, h: 10 },
    { device: "b", id: 1, x: 15, y: 0, w: 10, h: 10 },
    { device: "c", id: 1, x: 10, y: 20, w: 10, h: 10 },
  ];
  assert.deepEqual(g.snap(blocked, "a", 10), { dx: 0, dy: 0 });
});

test("globalRects + bounds dari dokumen K-6", () => {
  const doc = {
    devices: [
      { device: "self", x: 0, y: 0, monitors: [{ id: 1, x: 0, y: 0, w: 1920, h: 1080 }] },
      { device: "b", x: 1920, y: -200, monitors: [{ id: 7, x: 0, y: 0, w: 2560, h: 1440 }] },
    ],
  };
  const r = g.globalRects(doc);
  assert.deepEqual(r[1], { device: "b", id: 7, x: 1920, y: -200, w: 2560, h: 1440 });
  assert.deepEqual(g.bounds(r), { x: 0, y: -200, w: 4480, h: 1440 });
  assert.equal(g.bounds([]), null);
});

test("fitView/toView/toLogical: skala otomatis tanpa batas tetap", () => {
  const rects = [{ x: 0, y: 0, w: 8000, h: 2000 }];
  const v = g.fitView(rects, { w: 820, h: 420 }, 10);
  assert.equal(v.scale, 0.1);
  assert.deepEqual(g.toView(rects[0], v), { x: 10, y: 110, w: 800, h: 200 });
  assert.deepEqual(g.toLogical(25, -3, v), { dx: 250, dy: -30 });
  assert.deepEqual(g.fitView([], { w: 800, h: 400 }, 12), { scale: 1, ox: 12, oy: 12, bx: 0, by: 0 });
});

test("panah merapatkan celah di arah gerakan walau tepi lain lebih dekat", () => {
  const middle = { ...a, device: "b", x: 103 };
  for (const [x, y] of [[203, 0], [205, 0], [103, -100]]) {
    const rooms = [a, middle, { ...a, device: "c", x, y }];
    assert.deepEqual(g.snap(rooms, "b", 10, [-1, 0]), {dx: -3, dy: 0});
  }
});
