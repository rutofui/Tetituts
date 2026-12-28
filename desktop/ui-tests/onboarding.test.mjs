import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { UI_DIR, Element, mountPanel as mountAny, readRawFixtures } from "./harness.mjs";

// General tests use another OS so they give the same result on every machine.
// macOS has its own ordered list and is tested separately.
const mountPanel = (name, opts = {}) => mountAny(name, { ...opts, ctx: { os: "windows", ...(opts.ctx ?? {}) } });

const tick = () => new Promise((r) => setImmediate(r));
const row = (m, k) => m.root.querySelector(`[data-perm="${k}"]`);
const stateText = (m, k) => row(m, k).querySelector('[data-role="state"]').textContent;
const btn = (m, k) => row(m, k).querySelector('[data-action="request"]');
const summary = (m) => m.root.querySelector('[data-role="summary"]').textContent;
const message = (m) => m.root.querySelector('[data-role="message"]').textContent;

async function mounted(raw = readRawFixtures()) {
  const m = await mountPanel("onboarding", { raw });
  m.panel.update(raw.state);
  return m;
}

test("render: enam izin dengan teks status benar", async () => {
  const m = await mounted();
  assert.equal(m.root.querySelectorAll("li").length, 6);
  const want = { post_events: "Granted", listen_events: "Granted", accessibility: "Permission needed", local_network: "Granted", bluetooth: "Not requested", pasteboard: "Not applicable on this system" };
  for (const [k, t] of Object.entries(want)) assert.equal(stateText(m, k), t, k);
  assert.equal(row(m, "accessibility").querySelector('[data-state]').getAttribute("data-state"), "denied");
  assert.equal(summary(m), "2 permissions still needed.");
});

test("tombol sesuai status dan memanggil request persis", async () => {
  const m = await mounted();
  assert.equal(btn(m, "accessibility").textContent, "Allow");
  assert.equal(btn(m, "bluetooth").textContent, "Request permission");
  for (const k of ["post_events", "listen_events", "local_network", "pasteboard"]) assert.ok(btn(m, k) === null, `${k}: tanpa tombol`);
  btn(m, "accessibility").click();
  btn(m, "bluetooth").click();
  await tick();
  const c = m.ipc.calls();
  assert.deepEqual(c, [
    { cmd: "os_permissions_request", args: { which: "accessibility" } },
    { cmd: "os_permissions_request", args: { which: "bluetooth" } },
  ]);
});

test("request ditolak: pesan tampil, tidak crash", async () => {
  const m = await mounted();
  btn(m, "bluetooth").click();
  await tick();
  assert.match(message(m), /unavailable/);
});

test("Periksa ulang memanggil status dan merender hasil", async () => {
  const raw = readRawFixtures();
  const all = Object.fromEntries(Object.keys(raw.state.os_permissions).map((k) => [k, "granted"]));
  const m = await mountPanel("onboarding", { raw });
  m.ipc.useFake({ state: raw.state, handlers: { os_permissions_status: () => all } });
  m.panel.update(raw.state);
  m.root.querySelector('[data-action="recheck"]').click();
  await tick();
  assert.deepEqual(m.ipc.calls(), [{ cmd: "os_permissions_status", args: undefined }]);
  assert.equal(summary(m), "6 permissions granted.");
  assert.equal(stateText(m, "accessibility"), "Granted");
  assert.ok(btn(m, "accessibility") === null, "accessibility: tanpa tombol");
});

test("Periksa ulang belum_tersedia: pesan tampil, tampilan lama tetap", async () => {
  const m = await mounted();
  m.root.querySelector('[data-action="recheck"]').click();
  await tick();
  assert.match(message(m), /unavailable/);
  assert.equal(stateText(m, "accessibility"), "Permission needed");
});

test("state null aman; update berulang tidak menggandakan baris; mount tanpa panggilan", async () => {
  const raw = readRawFixtures();
  const m = await mountPanel("onboarding", { raw });
  assert.equal(m.root.querySelectorAll("li").length, 0);
  m.panel.update(null);
  m.panel.update({});
  assert.equal(m.root.querySelectorAll("li").length, 0);
  m.panel.update(raw.state);
  m.panel.update(raw.state);
  m.panel.update(raw.state);
  assert.equal(m.root.querySelectorAll("li").length, 6);
  assert.equal(m.root.querySelectorAll("button").length, 4);
  await tick();
  assert.deepEqual(m.ipc.calls(), []);
});

test("izin dengan status tak dikenal memerlukan pemeriksaan manual", async () => {
  const raw = structuredClone(readRawFixtures());
  for (const k of Object.keys(raw.state.os_permissions)) raw.state.os_permissions[k] = "granted";
  raw.state.os_permissions.local_network = "unknown";
  raw.state.os_permissions.bluetooth = "aneh";
  raw.state.os_permissions.pasteboard = "toString"; // n-N6: properti warisan bukan status
  const m = await mounted(raw);
  assert.equal(summary(m), "Check 3 permissions in system settings.");
  for (const k of ["local_network", "bluetooth", "pasteboard"]) {
    assert.equal(stateText(m, k), "Unknown", k);
    assert.ok(btn(m, k) === null, `${k}: tanpa tombol`);
  }
  assert.equal(m.root.querySelectorAll('[data-action="request"]').length, 0);
});

test("fokus tombol izin dipulihkan saat state berubah", async () => {
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); };
  try {
    const raw = structuredClone(readRawFixtures());
    const m = await mounted(raw);
    const old = btn(m, "bluetooth");
    old.closest = (sel) => (sel === "[data-perm]" ? row(m, "bluetooth") : null);
    m.root.ownerDocument.activeElement = old;
    focused.length = 0;
    const ns = structuredClone(raw.state);
    ns.os_permissions.accessibility = "granted";
    m.panel.update(ns);
    const fresh = btn(m, "bluetooth");
    assert.ok(fresh !== old, "tombol dibangun ulang");
    assert.ok(focused.length === 1 && focused[0] === fresh, "fokus ke tombol baru");
    m.panel.unmount();
  } finally { delete Element.prototype.focus; }
});

test("update dengan os_permissions sama tidak merender ulang", async () => {
  const raw = readRawFixtures();
  const m = await mounted(raw);
  const b = btn(m, "bluetooth");
  m.panel.update(structuredClone(raw.state));
  assert.ok(btn(m, "bluetooth") === b, "tombol tidak boleh dibangun ulang");
});

test("the macOS list keeps focus across checks and moves it to the next permission", async () => {
  const raw = readRawFixtures();
  Object.assign(raw.state.os_permissions, { accessibility: "denied", listen_events: "denied" });
  const m = await mountAny("onboarding", { raw, ctx: { os: "macos" } });
  m.ipc.useFake({ handlers: { os_permissions_status: () => structuredClone(raw.state.os_permissions) } });
  const seen = [];
  Element.prototype.focus = function () { seen.push(this); m.doc.activeElement = this; };
  try {
    m.panel.update(raw.state);
    const accessibility = btn(m, "accessibility");
    m.doc.activeElement = accessibility;
    m.root.querySelector('[data-action="recheck"]').click();
    await tick();
    assert.ok(btn(m, "accessibility") === accessibility);
    assert.equal(seen.length, 0);
    const updated = structuredClone(raw.state);
    updated.os_permissions.accessibility = "granted";
    m.panel.update(updated);
    assert.ok(seen.at(-1) === btn(m, "listen_events"));
  } finally { m.panel.unmount(); delete Element.prototype.focus; }
});

test("Wayland menjelaskan kapan dialog portal muncul", async () => {
  const raw = readRawFixtures();
  const m = await mountAny("onboarding", { raw, ctx: { os: "linux" } });
  raw.state.os_permissions = Object.fromEntries(Object.keys(raw.state.os_permissions).map(k => [k, "not_applicable"]));
  raw.state.os_permissions.post_events = "not_determined";
  m.panel.update(raw.state);
  assert.ok(!btn(m, "post_events"));
  assert.match(summary(m), /when a control session starts/);
  assert.match(row(m, "post_events").querySelector('[data-role="why"]').textContent, /Wayland/);
  m.panel.unmount();
});

test("recheck results persist until snapshot permissions change", async () => {
  const raw = readRawFixtures();
  const all = Object.fromEntries(Object.keys(raw.state.os_permissions).map((k) => [k, "granted"]));
  const m = await mountPanel("onboarding", { raw });
  m.ipc.useFake({ state: raw.state, handlers: { os_permissions_status: () => all } });
  m.panel.update(raw.state);
  m.root.querySelector('[data-action="recheck"]').click();
  await tick();
  assert.equal(summary(m), "6 permissions granted.");
  m.panel.update(structuredClone(raw.state)); // isi sama, referensi beda
  assert.equal(summary(m), "6 permissions granted.");
  assert.equal(stateText(m, "accessibility"), "Granted");
  const other = structuredClone(raw.state);
  other.os_permissions.accessibility = "granted";
  other.os_permissions.bluetooth = "denied";
  m.panel.update(other);
  assert.equal(stateText(m, "bluetooth"), "Permission needed");
  assert.equal(summary(m), "1 permission still needed.");
  m.panel.update(structuredClone(raw.state)); // kembali ke state lama: mengikuti state
  assert.equal(stateText(m, "accessibility"), "Permission needed");
});

test("unmount bersih: aksi async selesai setelah unmount tidak melempar", async () => {
  const raw = readRawFixtures();
  const m = await mountPanel("onboarding", { raw });
  let release;
  m.ipc.useFake({ state: raw.state, handlers: { os_permissions_status: () => new Promise((r) => { release = r; }), os_permissions_request: () => Promise.reject({ code: "x", message: "failed" }) } });
  m.panel.update(raw.state);
  m.root.querySelector('[data-action="recheck"]').click();
  btn(m, "bluetooth").click();
  m.panel.unmount();
  release(raw.state.os_permissions);
  await tick();
  assert.equal(m.root.querySelectorAll("li").length, 0);
});

test("aria: status polite dan aria-label tombol menyebut izin", async () => {
  const m = await mounted();
  const st = m.root.querySelector('[data-role="message"]');
  assert.equal(st.getAttribute("aria-live"), "polite");
  assert.equal(m.root.querySelector('[data-role="summary"]').getAttribute("aria-live"), "polite");
  assert.equal(btn(m, "accessibility").getAttribute("aria-label"), "Allow Accessibility");
  assert.equal(btn(m, "bluetooth").getAttribute("aria-label"), "Request permission Bluetooth");
  for (const b of m.root.querySelectorAll("button")) assert.equal(b.getAttribute("type"), "button");
});

test("onboarding.js tanpa string global Tauri", () => {
  const src = fs.readFileSync(path.join(UI_DIR, "panels", "onboarding.js"), "utf8");
  assert.ok(!src.includes("__TAURI__"));
});

async function onMac(change = {}, state = {}) {
  const raw = structuredClone(readRawFixtures());
  Object.assign(raw.state.os_permissions, change);
  Object.assign(raw.state, state);
  const shown = [];
  const m = await mountPanel("onboarding", { raw, ctx: { os: "macos", show: (...args) => shown.push(args) } });
  m.panel.update(raw.state);
  const next = change => {
    raw.state = structuredClone(raw.state);
    Object.assign(raw.state.os_permissions, change);
    m.panel.update(raw.state);
  };
  return { ...m, raw, shown, next, primary: () => m.root.querySelectorAll("button").filter(b => b.classList.contains("ui-primary")).map(b => b.closest?.("[data-perm]")?.getAttribute("data-perm") ?? b.parent.getAttribute("data-perm")) };
}
const group = (m, name) => m.root.querySelector(`[data-role="${name}-list"]`).children.map(li => li.getAttribute("data-perm"));

test("macOS lists each permission once, with what mouse and keyboard need first and in order", async t => {
  const m = await onMac({ accessibility: "denied", listen_events: "denied", post_events: "denied", local_network: "unknown", bluetooth: "not_determined", pasteboard: "denied" }, { candidates: [], peers: [] });
  t.after(() => m.panel.unmount());
  assert.deepEqual(group(m, "required"), ["accessibility", "listen_events"]);
  assert.deepEqual(group(m, "other"), ["local_network", "bluetooth", "pasteboard"]);
  assert.equal(m.root.querySelectorAll("li").length, 5);
  assert.equal(summary(m), "0 of 2 done");
  assert.deepEqual(m.primary(), ["accessibility"]);
  assert.equal(stateText(m, "local_network"), "Not reported by macOS");
  assert.equal(stateText(m, "bluetooth"), "Not requested");
  assert.equal(stateText(m, "pasteboard"), "Off");
  for (const li of m.root.querySelectorAll("li")) {
    assert.equal(li.querySelectorAll("button").filter(b => !b.hidden).length, 1, li.getAttribute("data-perm"));
  }
  m.next({ accessibility: "granted", post_events: "granted" });
  assert.equal(summary(m), "1 of 2 done");
  assert.ok(btn(m, "accessibility").hidden);
  assert.deepEqual(m.primary(), ["listen_events"]);
  m.next({ listen_events: "granted" });
  assert.equal(summary(m), "2 of 2 done");
  assert.deepEqual(m.primary(), []);
  m.next({ local_network: "denied" });
  assert.deepEqual(m.primary(), ["local_network"]);
});

test("macOS asks for the event permission when Accessibility itself is on", async t => {
  const m = await onMac({ accessibility: "granted", post_events: "denied", listen_events: "granted" }, { settings: { ...readRawFixtures().state.settings, shared_pointer: true } });
  t.after(() => m.panel.unmount());
  m.ipc.useFake({ state: m.raw.state, handlers: { os_permissions_request: () => undefined } });
  assert.equal(summary(m), "1 of 2 done");
  btn(m, "accessibility").click();
  await tick();
  assert.deepEqual(m.ipc.calls(), [{ cmd: "os_permissions_request", args: { which: "post_events" } }]);
  assert.match(message(m), /Accessibility, turn on Tetituts/);
});

test("macOS suggests a restart only after a visit to System Settings or when capture stopped", async () => {
  const listeners = {};
  const saved = [globalThis.addEventListener, globalThis.removeEventListener];
  globalThis.addEventListener = (type, fn) => { listeners[type] = fn; };
  globalThis.removeEventListener = (type, fn) => { if (listeners[type] === fn) delete listeners[type]; };
  try {
    const m = await onMac({ accessibility: "granted", listen_events: "denied" });
    let current = m.raw.state.os_permissions;
    m.ipc.useFake({ state: m.raw.state, handlers: {
      os_permissions_status: () => current,
      os_permissions_request: () => undefined,
      app_relaunch: () => undefined,
      app_reveal_location: () => "/Users/test/Applications/Test Build/Tetituts.app",
    } });
    const restart = m.root.querySelector('[data-role="restart"]');
    const help = m.root.querySelector('[data-role="macos-help"]');
    const reveal = m.root.querySelector('[data-action="reveal-app"]');
    assert.ok(help.contains(reveal));
    const relaunch = m.root.querySelector('[data-action="relaunch-app"]');
    assert.ok(restart.hidden && help.contains(relaunch));
    listeners.focus();
    await tick();
    assert.ok(restart.hidden, "returning without having opened the settings changes nothing");
    btn(m, "listen_events").click();
    await tick();
    assert.ok(restart.hidden, "not while the settings are open");
    listeners.focus();
    await tick();
    assert.ok(!restart.hidden && restart.contains(relaunch));
    assert.match(restart.querySelector("p").textContent, /Already turned it on\?/);
    assert.ok(restart.contains(reveal));
    reveal.click();
    await tick();
    assert.match(message(m), /Test Build\/Tetituts\.app/);
    relaunch.click();
    await tick();
    assert.equal(m.ipc.calls().at(-1).cmd, "app_relaunch");
    current = { ...current, listen_events: "granted" };
    listeners.focus();
    await tick();
    assert.equal(summary(m), "2 of 2 done");
    assert.ok(restart.hidden && help.contains(relaunch));
    assert.ok(help.contains(reveal));
    m.panel.update({ ...m.raw.state, os_permissions: current, capture: "failed" });
    assert.ok(!restart.hidden);
    assert.match(restart.querySelector("p").textContent, /capture isn’t running/);
    m.panel.unmount();
    assert.equal(listeners.focus, undefined, "the focus listener is removed");
  } finally { [globalThis.addEventListener, globalThis.removeEventListener] = saved; }
});

test("macOS reports Local Network as working only while a computer is found on it", async t => {
  const m = await onMac({ accessibility: "granted", listen_events: "granted", local_network: "unknown" }, { candidates: [{ source: "ble" }], peers: [] });
  t.after(() => m.panel.unmount());
  const connect = m.root.querySelector('[data-action="view-computers"]');
  assert.equal(stateText(m, "local_network"), "Not reported by macOS");
  assert.ok(connect.hidden && !btn(m, "local_network").hidden);
  m.ipc.useFake({ state: m.raw.state, handlers: { os_permissions_request: () => { throw Error(); } } });
  btn(m, "local_network").click();
  await tick();
  assert.match(message(m), /Privacy & Security → Local Network/);
  m.panel.update({ ...m.raw.state, candidates: [{ source: "lan" }] });
  assert.equal(stateText(m, "local_network"), "Working");
  assert.ok(!connect.hidden && btn(m, "local_network").hidden);
  connect.click();
  assert.deepEqual(m.shown, [["connect"]]);
  m.panel.update(m.raw.state);
  assert.equal(stateText(m, "local_network"), "Not reported by macOS");
});

test("the macOS list follows the pairing role and restores the configured role on a normal visit", async t => {
  const m = await onMac({ accessibility: "granted", listen_events: "denied", post_events: "denied" }, { me: { ...readRawFixtures().state.me, controller: false } });
  t.after(() => m.panel.unmount());
  const open = key => !btn(m, key).hidden;
  assert.deepEqual(group(m, "required"), ["accessibility"]);
  assert.equal(group(m, "other")[0], "listen_events");
  assert.equal(stateText(m, "listen_events"), "Off");
  assert.match(row(m, "listen_events").querySelector('[data-role="why"]').textContent, /Only needed to control other computers/);
  assert.equal(summary(m), "0 of 1 done");
  m.panel.setInputRoles({ source: true, target: true });
  assert.deepEqual(group(m, "required"), ["accessibility", "listen_events"]);
  assert.ok(open("accessibility") && open("listen_events"));
  m.panel.setInputRoles({ source: true, target: false });
  assert.ok(!open("accessibility") && open("listen_events"));
  m.panel.setInputRoles();
  assert.deepEqual(group(m, "required"), ["accessibility"]);
  m.panel.update({ ...m.raw.state, settings: { ...m.raw.state.settings, shared_pointer: true } });
  assert.deepEqual(group(m, "required"), ["accessibility", "listen_events"]);
  assert.equal(m.ipc.calls().filter(c => c.cmd === "os_permissions_request").length, 0);
});

test("Mac without BLE never prompts for Bluetooth, including after rechecking permissions", async () => {
  const raw = readRawFixtures();
  const m = await mountPanel("onboarding", { raw, ctx: { os: "macos" } });
  const withoutBle = { ...raw.state, support: [{ os: "macos", route: "ble", status: "not-in-build" }] };
  m.panel.update(withoutBle);
  assert.ok(row(m, "bluetooth") === null);
  m.root.querySelector('[data-action="recheck"]').click();
  await tick();
  m.panel.update(withoutBle);
  assert.ok(row(m, "bluetooth") === null);
  m.panel.update(raw.state);
  assert.ok(row(m, "bluetooth"));
  m.panel.unmount();
});

test("a slow permission recheck cannot roll back a newer system change", async t => {
  const raw = readRawFixtures();
  const m = await mounted(raw);
  t.after(() => m.panel.unmount());
  let resolve;
  m.ipc.useFake({ state: raw.state, handlers: { os_permissions_status: () => new Promise(r => { resolve = r; }) } });
  const recheck = m.root.querySelector('[data-action="recheck"]');
  recheck.click();
  recheck.click();
  assert.equal(m.ipc.calls().length, 1);
  assert.equal(recheck.getAttribute("aria-busy"), "true");
  const newer = structuredClone(raw.state);
  newer.os_permissions.accessibility = "granted";
  m.panel.update(newer);
  resolve(raw.state.os_permissions);
  await tick();
  assert.equal(stateText(m, "accessibility"), "Granted");
  assert.ok(!recheck.hasAttribute("aria-busy"));
});

test("a timed-out status read can be retried and a system request only opens once", async t => {
  const m = await mounted();
  t.after(() => m.panel.unmount());
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let finish;
  m.ipc.useFake({ state: m.raw.state, handlers: {
    os_permissions_status: () => new Promise(() => {}),
    os_permissions_request: () => new Promise(r => { finish = r; }),
  } });
  const check = m.root.querySelector('[data-action="recheck"]');
  check.click();
  t.mock.timers.tick(8000);
  await tick();
  assert.match(message(m), /too long/i);
  check.click();
  assert.equal(m.ipc.calls().length, 2);
  const action = btn(m, "accessibility");
  action.click();
  action.click();
  assert.equal(m.ipc.calls().filter(c => c.cmd === "os_permissions_request").length, 1);
  finish();
  await tick();
  assert.ok(!action.hasAttribute("aria-busy"));
});

test("Wayland shows live session access and opens recovery without prompting", async t => {
  const raw = readRawFixtures();
  const shown = [];
  const m = await mountAny("onboarding", { raw, ctx: { os: "linux", show: (...args) => shown.push(args) } });
  t.after(() => m.panel.unmount());
  const state = {
    ...raw.state,
    backends: { session: "wayland", wayland: true, caps: [] },
    os_permissions: { post_events: "not_determined", listen_events: "not_determined" },
    remote_input: "permission_denied", capture: "failed",
  };
  m.panel.update(state);
  const recovery = k => row(m, k).querySelector('[data-action="input-settings"]');
  assert.match(stateText(m, "post_events"), /permission/i);
  assert.match(stateText(m, "listen_events"), /stopped/i);
  recovery("post_events").click();
  recovery("listen_events").click();
  assert.deepEqual(shown, [["settings", { wayland: true, remoteInput: true }], ["settings", { capture: true }]]);
  assert.equal(m.ipc.calls().length, 0);
  m.panel.update({ ...state, remote_input: "ready", capture: "running" });
  for (const key of ["post_events","listen_events"]) {
    assert.ok(!recovery(key));
    assert.equal(stateText(m, key), "Granted for this session");
  }
  assert.doesNotMatch(summary(m), /when a control session/i);
  m.panel.update({ ...state, remote_input: "unsupported", capture: "running" });
  assert.equal(stateText(m, "post_events"), "Unavailable on this desktop");
  assert.match(summary(m), /RemoteDesktop.*EIS/);
  assert.ok(!recovery("post_events"));
  assert.ok(!row(m, "post_events").querySelector("button"));
  m.panel.update({ ...state, session_blocked: true });
  assert.match(stateText(m, "post_events"), /paused/i);
  assert.ok(!recovery("post_events"));
  assert.match(summary(m), /logind.*retry automatically/);
  const x11 = { ...state, backends: { session: "x11", wayland: false } };
  m.panel.update({ ...x11, session_blocked: true });
  assert.match(stateText(m, "listen_events"), /paused/i);
  assert.match(summary(m), /logind/);
  m.panel.update({ ...x11, session_blocked: false });
  assert.doesNotMatch(summary(m), /logind/);
  assert.doesNotMatch(stateText(m, "listen_events"), /paused/i);
});

test("macOS opens one settings window per request and allows a retry", async t => {
  const m = await onMac({ local_network: "denied", accessibility: "granted", listen_events: "granted" });
  t.after(() => m.panel.unmount());
  let finish;
  m.ipc.useFake({ state: m.raw.state, handlers: {
    os_permissions_request: () => new Promise((resolve, reject) => { finish = { resolve, reject }; }),
  } });
  const open = btn(m, "local_network");
  const count = () => m.ipc.calls().filter(c => c.cmd === "os_permissions_request").length;
  open.click();
  open.click();
  assert.equal(count(), 1);
  assert.equal(open.getAttribute("aria-busy"), "true");
  finish.reject(Error("settings unavailable"));
  await tick();
  assert.match(message(m), /Couldn’t open System Settings.*Local Network/);
  assert.ok(!open.hasAttribute("aria-disabled"));
  open.click();
  assert.equal(count(), 2);
  assert.equal(message(m), "");
  finish.resolve();
  await tick();
  assert.ok(!open.hasAttribute("aria-busy"));
  const connect = m.root.querySelector('[data-action="view-computers"]');
  connect.focus = () => { m.doc.activeElement = connect; };
  m.doc.activeElement = open;
  m.next({ local_network: "granted" });
  assert.ok(open.hidden);
  assert.ok(m.doc.activeElement === connect);
  open.click();
  assert.equal(count(), 2);
});

test("Held Enter does not reopen a permission prompt, Finder or Restart after a fast reply", async t => {
  const raw = readRawFixtures();
  Object.assign(raw.state.os_permissions, { accessibility: "denied", listen_events: "denied", local_network: "denied", pasteboard: "denied" });
  const m = await mountPanel("onboarding", { raw, ctx: { os: "macos" } });
  t.after(() => m.panel.unmount());
  m.panel.update(raw.state);
  m.panel.setInputRoles({ source: true, target: true });
  const buttons = m.root.querySelectorAll("button");
  assert.equal(buttons.length, 10);
  for (const btn of buttons) {
    const action = btn.getAttribute("data-action");
    for (const repeat of [false, true]) {
      let prevented = false;
      btn.dispatch("keydown", { key: "Enter", repeat, preventDefault() { prevented = true; } });
      assert.equal(prevented, repeat, action);
    }
  }
});
