const assert = require("node:assert/strict"),
  vm = require("node:vm"),
  fs = require("node:fs");
const Geometry = require("../../ui/legacy/geometry.js");
class Element {
  constructor() {
    this.handlers = {};
    this.style = {};
    this.dataset = {};
    this.classList = { toggle() {}, add() {}, remove() {} };
  }
  addEventListener(name, fn) {
    this.handlers[name] = fn;
  }
  setAttribute() {}
  append() {}
  replaceChildren() {}
  focus() {}
  querySelector() {
    return null;
  }
  querySelectorAll() {
    return [];
  }
  setPointerCapture(id) {
    this.capture = id;
  }
  hasPointerCapture(id) {
    return this.capture === id;
  }
  releasePointerCapture(id) {
    if (this.capture === id) this.capture = null;
  }
}
const elements = Object.fromEntries(
  [
    "#map",
    "#monitors",
    "#routes",
    "#status",
    "#apply",
    "#cancel",
    "#identify",
  ].map((id) => [id, new Element()]),
);
const document = new Element();
document.querySelector = (id) => elements[id];
document.createElement = () => new Element();
document.createElementNS = () => new Element();
const context = vm.createContext({ document, Geometry, setTimeout });
vm.runInContext(fs.readFileSync(__dirname + "/../../ui/legacy/editor.js", "utf8"), context);
const map = elements["#map"],
  layer = elements["#monitors"];
const target = { closest: () => ({ dataset: { id: "1" } }) };
const event = (id, x = 0) => ({
  pointerId: id,
  clientX: x,
  clientY: 0,
  button: 0,
  target,
  preventDefault() {},
});
const state = (expression) => vm.runInContext(expression, context);
layer.handlers.pointerdown(event(1));
layer.handlers.pointerdown(event(2));
map.handlers.pointermove(event(2, 30));
map.handlers.pointerup(event(2));
assert.equal(state("draft[0].x"), 100);
assert.equal(state("drag.pointerId"), 1);
map.handlers.pointermove(event(1, 30));
assert.equal(state("draft[0].x"), 130);
document.handlers.keydown({ key: "Escape", preventDefault() {} });
assert.equal(state("draft[0].x"), 100);
assert.equal(map.capture, null);
layer.handlers.pointerdown(event(3));
map.handlers.pointermove(event(3, 30));
map.handlers.lostpointercapture(event(3));
assert.equal(state("draft[0].x"), 100);
assert.equal(state("drag"), null);
console.log("pointer ownership checks passed");
layer.handlers.pointerdown(event(4));
map.handlers.pointermove(event(4, 30));
elements["#cancel"].handlers.click();
assert.equal(state("draft[0].x"), 100);
assert.equal(state("drag"), null);
assert.equal(map.capture, null);
