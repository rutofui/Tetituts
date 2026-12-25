import { test } from "node:test";
import assert from "node:assert/strict";
import { captionRooms } from "../ui/lib/captions.js";
import { watchSize } from "../ui/lib/resize.js";

const center = room => room.start + room.width / 2;
function check(spans, width) {
  const rooms = captionRooms(spans, width);
  assert.ok(rooms, `no place for ${JSON.stringify(spans)} in ${width}`);
  rooms.forEach((room, i) => {
    assert.ok(room.width >= 111.5, "every name has room");
    assert.ok(room.start >= -.01 && room.start + room.width <= width + .01, "inside the map");
    const c = center(room);
    assert.ok(c >= spans[i].left - .01 && c <= spans[i].right + .01, "under its own display");
    spans.forEach((other, k) => assert.ok(k === i || c <= other.left + .01 || c >= other.right - .01, "under no other display"));
    rooms.forEach((other, k) => assert.ok(k <= i || other.row !== room.row ||
      room.start + room.width <= other.start + .01 || other.start + other.width <= room.start + .01, "names never overlap"));
  });
  return rooms;
}
const inARow = (widths, total) => {
  const scale = total / widths.reduce((a, b) => a + b, 0);
  let x = 0;
  return widths.map(w => ({ left: x * scale, right: (x += w) * scale }));
};

test("names stay under their own displays for one to six computers in a row", () => {
  // 478 is the map in the smallest window.
  for (const width of [478, 700, 845, 1600]) {
    for (let n = 1; n <= 6; n++) {
      for (const widths of [Array(n).fill(1920), Array.from({ length: n }, (_, i) => i % 2 ? 2560 : 1512)]) {
        const rooms = check(inARow(widths, width), width);
        if (n === 1) assert.equal(rooms[0].row, 1);
      }
    }
  }
  const row = check(inARow([1, 1, 1], 900), 900);
  assert.deepEqual(row.map(r => r.row), [1, 1, 1], "one row while the names fit");
  assert.deepEqual(check(inARow([1, 1, 1, 1, 1], 450), 450).map(r => r.row), [1, 2, 1, 2, 1]);
});

test("a computer partly above another keeps its name under the part that shows", () => {
  const rooms = check([{ left: 0, right: 300 }, { left: 200, right: 600 }], 700);
  assert.ok(center(rooms[0]) <= 200 && center(rooms[1]) >= 300);
  // The order of the list does not have to follow the map.
  check([{ left: 400, right: 700 }, { left: 0, right: 390 }], 700);
});

test("names fall back to the numbered list when no position would be true", () => {
  assert.equal(captionRooms([{ left: 0, right: 300 }, { left: 0, right: 300 }], 700), null, "stacked");
  assert.equal(captionRooms([{ left: 0, right: 100 }, undefined], 700), null, "not on the map");
  assert.equal(captionRooms(inARow(Array(12).fill(1), 480), 480), null, "too many");
  assert.equal(captionRooms([], 480), null);
  assert.equal(captionRooms([{ left: 0, right: 10 }], 0), null);
});

test("a map that changes its own size settles before the next paint", t => {
  const saved = ["ResizeObserver", "requestAnimationFrame", "cancelAnimationFrame"].map(k => [k, globalThis[k]]);
  t.after(() => { for (const [k, v] of saved) if (v) globalThis[k] = v; else delete globalThis[k]; });
  let deliver, observed = 0, frames = [];
  globalThis.ResizeObserver = class {
    constructor(callback) { deliver = callback; }
    observe() { observed++; }
    unobserve() { observed--; }
    disconnect() { observed = 0; }
  };
  globalThis.requestAnimationFrame = run => frames.push(run);
  globalThis.cancelAnimationFrame = () => { frames = []; };
  const box = { width: 900, height: 400 };
  const node = { getBoundingClientRect: () => ({ ...box }) };
  const seen = [];
  const stop = watchSize(node, () => {
    seen.push(box.height);
    if (box.width < 500) box.height = 380; // The names below took a second row.
  });
  deliver();
  assert.deepEqual(seen, [400]);
  assert.equal(observed, 1);
  deliver();
  assert.deepEqual(seen, [400], "the same size is not handled twice");

  Object.assign(box, { width: 480, height: 400 });
  deliver();
  assert.deepEqual(seen, [400, 400, 380], "the second size is drawn in the same frame");
  assert.equal(observed, 0, "nothing is left for the browser to report");
  frames.shift()();
  assert.equal(observed, 1);
  deliver();
  assert.equal(seen.length, 3);
  assert.equal(observed, 1);

  // A size that never settles must not hang the window.
  let turns = 0;
  watchSize(node, () => { turns++; box.height++; });
  deliver();
  assert.equal(turns, 3);
  stop();
});
