const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");
const { test } = require("node:test");

class Element {
  constructor() {
    this.handlers = {};
    this.hidden = false;
    this.disabled = false;
    this.value = "";
    this.textContent = "";
    this.checked = false;
    this.options = [];
  }

  addEventListener(type, handler) { this.handlers[type] = handler; }
  setAttribute(name, value) { this[name] = value; }
  append(option) { this.options.push(option); }
  replaceChildren(...children) { this.options = children; }
  focus() { this.owner.activeElement = this; }
  setPointerCapture() {}
  fire(type, event = {}) {
    return this.handlers[type]?.({ preventDefault() {}, target: this, ...event });
  }
}

function deferred() {
  let resolve;
  const promise = new Promise((done) => { resolve = done; });
  return { promise, resolve };
}

function setup(invoke, intervals = []) {
  const ids = [
    "panel", "pad", "status", "identity", "receive", "connect", "device-note",
    "stop", "endpoint", "certificate", "fingerprint", "announce",
    "own-certificate", "own-fingerprint", "own", "candidates", "candidates-wrap",
    "lan", "lan-status",
  ];
  const elements = Object.fromEntries(ids.map((id) => [id, new Element()]));
  const document = {
    hidden: false,
    activeElement: null,
    getElementById: (id) => elements[id.replace(/^peer-/, "")],
    createElement: () => new Element(),
    addEventListener() {},
  };
  for (const element of Object.values(elements)) element.owner = document;

  const context = vm.createContext({
    document,
    window: { addEventListener() {} },
    setInterval(callback) { intervals.push(callback); },
    __TAURI__: { core: { invoke } },
  });
  vm.runInContext(fs.readFileSync(__dirname + "/../../ui/legacy/devices.js", "utf8"), context);
  return elements;
}

const tick = () => new Promise((resolve) => setImmediate(resolve));

test("Tauri device pad sends nothing until focused", async () => {
  const calls = [];
  const elements = setup(async (command, args) => {
    calls.push([command, args]);
    if (command === "peer_status") return { state: "active", role: "controller", message: "active" };
    return {};
  });
  await tick();

  elements.pad.fire("keydown", { code: "KeyA" });
  elements.pad.fire("wheel", { deltaX: 1, deltaY: -1 });
  assert.equal(calls.some(([command]) => command === "send_test_input"), false);
});

test("Escape drops queued input and ignores an in-flight poll after stop", async () => {
  const pendingInput = deferred();
  const stalePoll = deferred();
  const pendingStop = deferred();
  const calls = [];
  const intervals = [];
  let statusCalls = 0;

  const elements = setup((command, args) => {
    calls.push([command, args]);
    if (command === "peer_status") {
      statusCalls++;
      if (statusCalls === 1) {
        return Promise.resolve({ state: "active", role: "controller", message: "active" });
      }
      if (statusCalls === 2) return stalePoll.promise;
      return Promise.resolve({ state: "idle", role: null, message: "idle" });
    }
    if (command === "send_test_input") return pendingInput.promise;
    if (command === "stop_peer") return pendingStop.promise;
    return Promise.resolve({});
  }, intervals);
  await tick();

  const poll = intervals.find((callback) => callback.name === "poll");
  assert.ok(poll, "peer status poll is registered");
  const runningPoll = poll();
  await tick();
  assert.equal(statusCalls, 2);

  elements.pad.focus();
  elements.pad.fire("keydown", { code: "KeyA" });
  elements.pad.fire("keydown", { code: "KeyB" });
  elements.pad.fire("keydown", { code: "Escape" });
  await tick();
  assert.equal(calls.filter(([command]) => command === "send_test_input").length, 1);
  assert.equal(calls.some(([command]) => command === "stop_peer"), true);
  assert.equal(elements.status.textContent, "active");

  stalePoll.resolve({ state: "active", role: "controller", message: "stale active" });
  await runningPoll;
  assert.equal(elements.status.textContent, "active");

  pendingStop.resolve({});
  pendingInput.resolve({});
  await tick();
  await tick();
  assert.equal(elements.status.textContent, "idle");
  assert.equal(calls.filter(([command]) => command === "send_test_input").length, 1);
});

test("LAN discovery starts only on click and selection only fills endpoint", async () => {
  const calls = [];
  const elements = setup(async (command, args) => {
    calls.push([command, args]);
    if (command === "peer_status") return { state: "idle", role: null };
    if (command === "lan_devices") return [{ name: "peer", addresses: ["192.0.2.4:9"] }];
    return {};
  });
  await tick();

  assert.equal(calls.some(([command]) => command === "lan_devices"), false);
  elements.lan.fire("click");
  await tick();
  const lanCalls = calls.filter(([command]) => command === "lan_devices");
  assert.equal(JSON.stringify(lanCalls.map(([, args]) => args)), '[{"enabled":true}]');

  elements.candidates.value = "192.0.2.4:9";
  elements.candidates.fire("change", { target: elements.candidates });
  await tick();
  assert.equal(elements.endpoint.value, "192.0.2.4:9");
  assert.equal(calls.some(([command]) => command === "start_peer"), false);
  assert.equal(calls.some(([command]) => command === "send_test_input"), false);
});

test("Quartz wheel direction is inverted into HID scroll direction", async () => {
  const calls = [];
  const elements = setup(async (command, args) => {
    calls.push([command, args]);
    if (command === "peer_status") return { state: "active", role: "controller" };
    return {};
  });
  await tick();

  elements.pad.focus();
  elements.pad.fire("wheel", { deltaX: 1, deltaY: -1 });
  await tick();
  const input = calls.find(([command]) => command === "send_test_input")?.[1].input;
  assert.equal(JSON.stringify(input), '{"kind":"scroll","dx":-1,"dy":1}');
});
