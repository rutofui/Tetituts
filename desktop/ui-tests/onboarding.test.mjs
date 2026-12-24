import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { UI_DIR, Element, mountPanel as mountAny, readRawFixtures } from "./harness.mjs";

// Tes generik memakai OS non-macOS agar hasilnya sama di mesin mana pun; macOS menampilkan
// "Open System Settings" untuk izin yang hanya bisa diatur di Pengaturan Sistem (diuji terpisah).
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
  assert.equal(m.root.querySelectorAll("button").length, 3);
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

test("panduan macOS mempertahankan fokus setelah pemeriksaan dan memindahkannya ke izin berikutnya", async () => {
  const raw = readRawFixtures();
  Object.assign(raw.state.os_permissions, { accessibility: "denied", listen_events: "denied" });
  const m = await mountAny("onboarding", { raw, ctx: { os: "macos" } });
  m.ipc.useFake({ handlers: { os_permissions_status: () => structuredClone(raw.state.os_permissions) } });
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); };
  try {
    m.panel.update(raw.state);
    const accessibility = m.root.querySelector('[data-action="guide-accessibility"]');
    m.doc.activeElement = accessibility;
    m.root.querySelector('[data-action="recheck"]').click();
    await tick();
    assert.ok(m.root.querySelector('[data-action="guide-accessibility"]') === accessibility);
    const updated = structuredClone(raw.state);
    updated.os_permissions.accessibility = "granted";
    m.panel.update(updated);
    assert.equal(focused.at(-1)?.getAttribute("data-action"), "guide-listen");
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

test("macOS: akses jaringan lokal, bantuan input terpisah dan periksa ulang saat fokus", async () => {
  const listeners = {};
  const origAdd = globalThis.addEventListener;
  const origRem = globalThis.removeEventListener;
  globalThis.addEventListener = (t, fn) => { listeners[t] = fn; };
  globalThis.removeEventListener = (t, fn) => { if (listeners[t] === fn) delete listeners[t]; };
  try {
    const raw = structuredClone(readRawFixtures());
    raw.state.os_permissions.local_network = "denied";
    raw.state.os_permissions.pasteboard = "not_determined";
    raw.state.os_permissions.accessibility = "granted"; // izin input lengkap: tombol jaringan jadi aksi utama
    const all = Object.fromEntries(Object.keys(raw.state.os_permissions).map((k) => [k, "granted"]));
    const m = await mountPanel("onboarding", { raw, ctx: { os: "macos" } });
    m.ipc.useFake({
      state: raw.state,
      handlers: {
        os_permissions_status: () => all,
        os_permissions_request: () => undefined,
        app_reveal_location: () => "/Applications/Tetituts.app",
        app_relaunch: () => undefined,
      },
    });
    m.panel.update(raw.state);
    const tick = () => new Promise((r) => setImmediate(r));

    const guide = m.root.querySelector("[data-macos-guide]");
    assert.ok(guide && !guide.hasAttribute("hidden"), "panduan macOS tampil");
    assert.ok(m.root.querySelector('[data-role="macos-help"]'), "bantuan pemecahan masalah tersedia");
    const openNetwork = m.root.querySelector('[data-action="network-settings"]');
    const seeDevices = m.root.querySelector('[data-action="network-devices"]');
    assert.ok(openNetwork.hasAttribute("data-primary"));
    openNetwork.click();
    await tick();
    assert.ok(seeDevices.hasAttribute("data-primary"));
    assert.deepEqual(m.ipc.calls()[0].args, { which: "local_network" });
    let shown;
    m.ctx.show = (panel) => { shown = panel; };
    seeDevices.click();
    assert.equal(shown, "connect");
    assert.equal(btn(m, "pasteboard").textContent, "Open System Settings");
    assert.equal(m.root.querySelectorAll("li").length, 5);

    m.root.querySelector('[data-action="reveal-app"]').click();
    await tick();
    assert.match(message(m), /\/Applications\/Tetituts\.app/);

    m.root.querySelector('[data-action="relaunch-app"]').click();
    await tick();

    assert.equal(typeof listeners.focus, "function");
    listeners.focus();
    await tick();
    const calls = m.ipc.calls();
    assert.deepEqual(calls.map((c) => c.cmd), ["os_permissions_request", "app_reveal_location", "app_relaunch", "os_permissions_status"]);
    assert.ok(m.root.querySelector('[data-role="summary"]').hidden);
    assert.ok(openNetwork.hidden);
    m.panel.unmount();
    assert.equal(listeners.focus, undefined, "listener focus dibersihkan saat unmount");
  } finally {
    if (origAdd === undefined) delete globalThis.addEventListener;
    else globalThis.addEventListener = origAdd;
    if (origRem === undefined) delete globalThis.removeEventListener;
    else globalThis.removeEventListener = origRem;
  }
});

test("macOS: status LAN yang tak terbaca mengikuti penemuan perangkat tanpa menganggap izin diberikan", async () => {
  const raw = readRawFixtures();
  Object.assign(raw.state.os_permissions, { accessibility: "granted", local_network: "unknown" });
  raw.state.candidates = [{ source: "ble" }];
  raw.state.peers = [];
  const m = await mountPanel("onboarding", { raw, ctx: { os: "macos" } });
  m.panel.update(raw.state);
  const title = m.root.querySelector('[id="onb-network-title"]');
  const help = m.root.querySelector('[data-role="macos-help"]');
  assert.equal(title.textContent, "Connect over the local network");
  assert.ok(help.contains(m.root.querySelector('[data-action="relaunch-app"]')));
  assert.equal(help.hasAttribute("open"), false);
  m.ipc.useFake({ state: raw.state, handlers: { os_permissions_request: () => { throw Error(); } } });
  m.root.querySelector('[data-action="network-settings"]').click();
  await tick();
  assert.match(m.root.querySelector('[data-role="network-message"]').textContent, /Privacy & Security → Local Network/);
  m.panel.update({ ...raw.state, candidates: [{ source: "lan" }] });
  assert.match(title.textContent, /Devices found/);
  m.panel.update(raw.state);
  assert.equal(title.textContent, "Connect over the local network");
  m.panel.unmount();
});

// ---- audit UI/UX 3 ----
test("macOS: izin input yang hilang tampil di atas kartu jaringan dan memegang tombol utama", async () => {
  const raw = structuredClone(readRawFixtures());
  Object.assign(raw.state.os_permissions, { accessibility: "denied", listen_events: "denied", local_network: "denied" });
  const m = await mountPanel("onboarding", { raw, ctx: { os: "macos" } });
  m.panel.update(raw.state);
  const top = (n) => { while (n.parent !== m.root) n = n.parent; return m.root.children.indexOf(n); };
  const guide = () => m.root.querySelector("[data-macos-guide]");
  const network = () => m.root.querySelector('[data-action="network-settings"]');
  const primary = () => m.root.querySelectorAll("[data-primary]").map((b) => b.getAttribute("data-action"));
  assert.ok(top(guide()) < top(network()), "panduan izin input lebih dulu");
  assert.deepEqual(primary(), ["guide-accessibility"], "hanya satu tombol utama, bukan tombol jaringan");
  // Izin input lengkap: kartu jaringan kembali ke atas dan mengambil tombol utama.
  const done = structuredClone(raw.state);
  Object.assign(done.os_permissions, { accessibility: "granted", listen_events: "granted" });
  m.panel.update(done);
  assert.ok(top(network()) < top(guide()), "kartu jaringan lebih dulu");
  assert.deepEqual(primary(), ["network-settings"]);
  m.panel.unmount();
});

test("Mac input guide follows the pairing role and restores the configured role on a normal visit", async () => {
  const raw = readRawFixtures();
  const s = raw.state;
  Object.assign(s.os_permissions, { accessibility: "granted", listen_events: "denied", post_events: "denied" });
  s.me.controller = false;
  const m = await mountPanel("onboarding", { raw, ctx: { os: "macos" } });
  const guide = action => m.root.querySelector(`[data-action="guide-${action}"]`);
  m.panel.update(s);
  assert.ok(guide("accessibility") && !guide("listen"));
  assert.equal(stateText(m, "listen_events"), "Optional");
  assert.doesNotMatch(m.root.querySelector('[data-role="macos-help"]').textContent, /Input Monitoring/);
  m.panel.setInputRoles({ source: true, target: true });
  assert.ok(guide("accessibility") && guide("listen"));
  m.panel.setInputRoles({ source: true, target: false });
  assert.ok(!guide("accessibility") && guide("listen"));
  m.panel.setInputRoles();
  assert.ok(guide("accessibility") && !guide("listen"));
  m.panel.update({ ...s, settings: { ...s.settings, shared_pointer: true } });
  assert.ok(guide("accessibility") && guide("listen"));
  assert.equal(m.ipc.calls().filter(c => c.cmd === "os_permissions_request").length, 0);
  m.panel.unmount();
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

test("macOS opens one Local Network settings window per request and allows retry", async t => {
  const raw = readRawFixtures();
  raw.state.os_permissions.local_network = "denied";
  const m = await mountPanel("onboarding", { raw, ctx: { os: "macos" } });
  t.after(() => m.panel.unmount());
  m.panel.update(raw.state);
  let finish;
  m.ipc.useFake({ state: raw.state, handlers: {
    os_permissions_request: () => new Promise((resolve, reject) => { finish = { resolve, reject }; }),
  } });
  const open = m.root.querySelector('[data-action="network-settings"]');
  const message = m.root.querySelector('[data-role="network-message"]');
  const count = () => m.ipc.calls().filter(c => c.cmd === "os_permissions_request").length;
  open.click();
  open.click();
  assert.equal(count(), 1);
  assert.equal(open.getAttribute("aria-busy"), "true");
  finish.reject(Error("settings unavailable"));
  await tick();
  assert.match(message.textContent, /Local Network/);
  assert.ok(!open.hasAttribute("aria-disabled"));
  open.click();
  assert.equal(count(), 2);
  assert.equal(message.textContent, "");
  finish.resolve();
  await tick();
  assert.ok(!open.hasAttribute("aria-busy"));
  const devices = m.root.querySelector('[data-action="network-devices"]');
  devices.focus = () => { m.root.ownerDocument.activeElement = devices; };
  m.root.ownerDocument.activeElement = open;
  m.panel.update({ ...raw.state, os_permissions: { ...raw.state.os_permissions, local_network: "granted" } });
  assert.ok(open.hidden);
  assert.ok(m.root.ownerDocument.activeElement === devices);
  open.click();
  assert.equal(count(), 2);
});

test("Held Enter does not reopen a permission prompt, Finder or Restart after a fast reply", async t => {
  const raw = readRawFixtures();
  Object.assign(raw.state.os_permissions, { accessibility: "denied", listen_events: "denied", local_network: "denied" });
  const m = await mountPanel("onboarding", { raw, ctx: { os: "macos" } });
  t.after(() => m.panel.unmount());
  m.panel.update(raw.state);
  m.panel.setInputRoles({ source: true, target: true });
  for (const action of ["guide-accessibility", "guide-listen", "network-settings", "recheck", "reveal-app", "relaunch-app"]) {
    const btn = m.root.querySelector('[data-action="' + action + '"]');
    assert.ok(btn, action);
    for (const repeat of [false, true]) {
      let prevented = false;
      btn.dispatch("keydown", { key: "Enter", repeat, preventDefault() { prevented = true; } });
      assert.equal(prevented, repeat, action);
    }
  }
});
