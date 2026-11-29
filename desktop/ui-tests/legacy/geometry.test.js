const assert = require("node:assert/strict");
const g = require("../../ui/legacy/geometry.js");
const a = { pc: "a", x: 0, y: 0, w: 100, h: 100 };
const b = { pc: "b", x: 100, y: 50, w: 100, h: 100 };
assert.deepEqual(g.contacts([a, b]), [{ x1: 100, y1: 50, x2: 100, y2: 100 }]);
assert.equal(g.contacts([a, { ...b, y: 100 }]).length, 0);
assert.equal(g.contacts([a, { ...b, offline: true }]).length, 0);
assert.equal(g.contacts([a, { ...b, pc: "a" }]).length, 0);
assert.equal(g.collisions([a, { ...b, x: 99 }]), true);
assert.equal(g.collisions([a, b]), false);
const pair = [
  { ...a },
  { ...b, x: 107 },
  { pc: "b", x: 207, y: 50, w: 50, h: 100 },
];
g.snap(pair, "b");
assert.equal(pair[1].x, 100);
assert.equal(pair[2].x, 200);
console.log("fixture geometry checks passed");
const boundary = [
  { pc: "a", x: 0, y: 0, w: 10, h: 10 },
  { pc: "a", x: 890, y: 0, w: 10, h: 10 },
  { pc: "b", x: 15, y: 0, w: 10, h: 10 },
];
assert.deepEqual(g.safeSnap(boundary, "a", 900, 500), boundary);
const blocked = [
  { pc: "a", x: 0, y: 0, w: 10, h: 10 },
  { pc: "a", x: 0, y: 20, w: 10, h: 10 },
  { pc: "b", x: 15, y: 0, w: 10, h: 10 },
  { pc: "c", x: 10, y: 20, w: 10, h: 10 },
];
assert.deepEqual(g.safeSnap(blocked, "a", 900, 500), blocked);
