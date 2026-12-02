import test from "node:test";
import assert from "node:assert/strict";
import { createDocument, mountPanel, readRawFixtures, UI_DIR } from "./harness.mjs";
import { pathToFileURL } from "node:url";
import path from "node:path";
import fs from "node:fs";

const mod = await import(pathToFileURL(path.join(UI_DIR, "panels", "settings.js")).href);
const { validateSettings, chordValid } = mod;
const tick = () => new Promise((r) => setTimeout(r, 0));

async function open(opts = {}) {
  const m = await mountPanel("settings", { ctx: { os: "macos" }, ...opts });
  await tick();
  return m;
}
const q = (m, sel) => m.root.querySelector(sel);
const field = (m, f) => q(m, `[data-field="${f}"]`);
const err = (m, k) => q(m, `[data-error="${k}"]`).textContent;
const setCalls = (m) => m.ipc.calls().filter((c) => c.cmd === "settings_set");
// Sunting seperti pengguna: ubah nilai lalu picu event input/change.
const edit = (m, f, v) => {
  const n = field(m, f);
  if (typeof v === "boolean") n.checked = v; else n.value = v;
  n.dispatch("input");
  n.dispatch("change");
};
const rawSettings = () => readRawFixtures().events.settings;

test("memuat dari settings_get", async () => {
  const m = await open();
  assert.equal(field(m, "name").value, "MacBook Ahmad");
  assert.equal(field(m, "port").value, "24832");
  assert.equal(field(m, "controller").checked, true);
  assert.equal(field(m, "chord_ctrl").checked, true);
  assert.equal(field(m, "chord_meta").checked, false);
  assert.equal(field(m, "chord_key").value, "Escape");
  assert.equal(field(m, "chord_key").tagName, "SELECT");
  assert.equal(field(m, "chord_key").querySelector('option[value="KeyQ"]').textContent, "Q");
  assert.equal(field(m, "exp_ble").checked, true);
  assert.match(field(m, "receive_dir").textContent, /\/Users\/ahmad\/Tetituts/);
  assert.ok(m.ipc.calls().some((c) => c.cmd === "settings_get"));
});

test("pembaruan memeriksa versi, meminta klik pemasangan, dan memulihkan tombol saat rilis berubah", async () => {
  const attempts = [];
  const m = await open({ ctx: { os: "macos", ipc: { async invoke(cmd, args) {
    if (cmd === "settings_get") return rawSettings();
    if (cmd === "app_update_info") return { version: "0.1.4", enabled: true };
    if (cmd === "app_update_check") return "0.1.5";
    if (cmd === "app_update_install") {
      attempts.push(args.version);
      throw { code: "versi_berubah", message: "Periksa pembaruan kembali." };
    }
  } } } });
  const button = q(m, '[data-action="app-update"]');
  assert.equal(q(m, '[data-role="app-version"]').textContent, "Versi terpasang 0.1.4");
  assert.equal(button.hidden, false);
  button.click();
  await tick();
  assert.equal(button.textContent, "Pasang versi 0.1.5");
  assert.deepEqual(attempts, []);
  button.click();
  await tick();
  assert.deepEqual(attempts, ["0.1.5"]);
  assert.equal(button.textContent, "Periksa pembaruan");
  assert.equal(button.hasAttribute("disabled"), false);
});

test("pembaruan otomatis tersimpan dan memasang versi baru saat aplikasi dibuka kembali", async () => {
  const storage = new Map();
  const attempts = [];
  let checks = 0;
  let releaseCheck;
  const checkedVersion = new Promise((resolve) => { releaseCheck = resolve; });
  function startSettings(enabled = true) {
    const doc = createDocument(["settings"]);
    doc.defaultView = { localStorage: {
      getItem: (key) => storage.get(key),
      setItem: (key, value) => storage.set(key, value),
    } };
    const root = doc.querySelector('[data-panel="settings"]');
    const panel = mod.mount(root, { os: "macos", ipc: { async invoke(cmd, args) {
      if (cmd === "settings_get") return rawSettings();
      if (cmd === "app_update_info") return { version: "0.1.4", enabled };
      if (cmd === "app_update_check") {
        checks += 1;
        return checkedVersion;
      }
      if (cmd === "app_update_install") attempts.push(args.version);
    } } });
    return { root, panel, toggle: root.querySelector('[id="settings-auto-update"]') };
  }

  const first = startSettings();
  await tick();
  assert.equal(first.toggle.checked, false);
  assert.equal(checks, 0);
  first.toggle.checked = true;
  first.toggle.dispatch("change");
  first.panel.unmount();

  const disabled = startSettings(false);
  await tick();
  assert.ok(disabled.toggle.hasAttribute("disabled"));
  assert.equal(checks, 0);
  disabled.panel.unmount();

  const next = startSettings();
  await tick();
  assert.equal(next.toggle.checked, true);
  assert.equal(checks, 1);
  edit(next, "name", "Belum disimpan");
  releaseCheck("0.1.5");
  await tick();
  assert.deepEqual(attempts, []);
  assert.match(q(next, '[data-role="app-update-status"]').textContent, /Simpan perubahan/);
  next.panel.unmount();

  const clean = startSettings();
  await tick();
  assert.deepEqual(attempts, ["0.1.5"]);
  assert.match(q(clean, '[data-role="app-update-status"]').textContent, /Memulai ulang/);
});

test("cadangan state.settings bila settings_get gagal", async () => {
  const raw = readRawFixtures();
  delete raw.events.settings; // tanpa handler -> belum_tersedia
  raw.state.settings = { ...rawSettings(), name: "Dari State" };
  const m = await open({ raw, ctx: { os: "macos", state: { get: () => raw.state } } });
  assert.equal(field(m, "name").value, "Dari State");
});

test("simpan mengirim objek lengkap dengan perubahan", async () => {
  const m = await open();
  edit(m, "name", "  Laptop Baru ");
  edit(m, "port", "30000");
  edit(m, "auto_accept_files", true);
  edit(m, "chord_meta", true);
  edit(m, "chord_key", "KeyQ");
  edit(m, "exp_wayland", true);
  q(m, '[data-action="save"]').click();
  await tick();
  const calls = setCalls(m);
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0].args, {
    settings: {
      ...rawSettings(),
      name: "Laptop Baru",
      port: 30000,
      auto_accept_files: true,
      chord: { ctrl: true, alt: true, shift: true, meta: true, key: "KeyQ" },
      experimental: { drag_native: false, ble: true, wayland: true },
    },
  });
  assert.deepEqual(m.notes, ["Pengaturan disimpan"]);
});

test("validasi: nama kosong, port tak sah, chord tak sah, tanpa invoke", async () => {
  const m = await open();
  const save = () => { q(m, '[data-action="save"]').click(); return tick(); };
  edit(m, "name", "   ");
  await save();
  assert.match(err(m, "name"), /kosong/);
  edit(m, "name", "x".repeat(64));
  await save();
  assert.match(err(m, "name"), /panjang/);
  edit(m, "name", "ok");
  for (const p of ["0", "65536", "abc", "", "80.5"]) {
    edit(m, "port", p);
    await save();
    assert.match(err(m, "port"), /1 sampai 65535/, p);
  }
  edit(m, "port", "80");
  for (const k of ["ctrl", "alt", "shift", "meta"]) edit(m, `chord_${k}`, false);
  await save();
  assert.match(err(m, "chord"), /tombol pengubah/);
  edit(m, "chord_ctrl", true);
  edit(m, "chord_key", "Foo");
  await save();
  assert.match(err(m, "chord"), /tombol utama/);
  assert.equal(setCalls(m).length, 0);
  assert.deepEqual(m.notes, []);
});

test("fungsi murni validateSettings dan chordValid", () => {
  const ok = { name: "a", port: 1, chord: { ctrl: true, alt: false, shift: false, meta: false, key: "F24" } };
  assert.equal(validateSettings(ok).ok, true);
  assert.equal(validateSettings({ ...ok, port: 65535 }).ok, true);
  assert.equal(validateSettings({ ...ok, port: "24832" }).ok, true);
  assert.equal(validateSettings({ ...ok, port: 65536 }).errors.port !== undefined, true);
  assert.equal(validateSettings({ ...ok, name: "é".repeat(32) }).errors.name !== undefined, true); // 64 byte
  const c = (key, ctrl = true) => ({ ctrl, alt: false, shift: false, meta: false, key });
  for (const k of ["Escape", "KeyA", "Digit0", "F1", "F12", "F24", "Space", "ArrowUp", "Minus"]) assert.equal(chordValid(c(k)), true, k);
  for (const k of ["F0", "F25", "F01", "Digit10", "Keya", "KeyAB", "Esc", "", "Foo", "ShiftLeft"]) assert.equal(chordValid(c(k)), false, k);
  assert.equal(chordValid(c("Escape", false)), false);
  assert.equal(chordValid(null), false);
});

test("pick_receive_dir sukses mengubah folder, batal tidak berubah", async () => {
  let reply = { path: "/tmp/terima", label: "Terima" };
  const m2 = await open();
  m2.ipc.useFake({ state: m2.raw.state, handlers: { ...m2.fake.handlers, pick_receive_dir: () => reply } });
  q(m2, '[data-action="pick-dir"]').click();
  await tick();
  assert.match(field(m2, "receive_dir").textContent, /Terima.*\/tmp\/terima/);
  q(m2, '[data-action="save"]').click();
  await tick();
  assert.equal(setCalls(m2)[0].args.settings.receive_dir, "/tmp/terima");
  // batal
  reply = null;
  q(m2, '[data-action="pick-dir"]').click();
  await tick();
  assert.match(field(m2, "receive_dir").textContent, /\/tmp\/terima/);
  reply = undefined;
  q(m2, '[data-action="pick-dir"]').click();
  await tick();
  assert.match(field(m2, "receive_dir").textContent, /\/tmp\/terima/);
  assert.equal(err(m2, "form"), "");
});

test("galat settings_set ditampilkan tanpa melempar dan tanpa notifikasi", async () => {
  const m = await open();
  m.ipc.useFake({
    state: m.raw.state,
    handlers: { ...m.fake.handlers, settings_set: () => { throw { code: "port_dipakai", message: "Port sudah dipakai" }; } },
  });
  q(m, '[data-action="save"]').click();
  await tick();
  assert.match(err(m, "form"), /Port sudah dipakai/);
  assert.deepEqual(m.notes, []);
});

test("suntingan belum disimpan tidak ditimpa update(state)", async () => {
  const m = await open();
  edit(m, "name", "Suntingan");
  field(m, "name").dispatch("input");
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), name: "Dari Backend" } });
  assert.equal(field(m, "name").value, "Suntingan");
});

test("label status dukungan mengikuti state.support", async () => {
  const m = await open();
  const lbl = (k) => q(m, `[data-support="${k}"]`).textContent;
  // fixture app_state: hanya dua sel -> tidak ada sel cocok = belum terverifikasi
  assert.equal(lbl("controller"), "Belum terverifikasi pada perangkat nyata");
  assert.equal(lbl("ble"), "Belum terverifikasi pada perangkat nyata");
  const cell = (feature, status, extra = {}) => ({ os: "macos", role: "both", feature, route: "lan", status, ...extra });
  m.panel.update({
    ...m.raw.state,
    support: [
      { os: "macos", role: "controller", feature: "capture", route: "lan", status: "menunggu-gerbang" },
      cell("file_transfer", "adaptor-terkompilasi"),
      cell("drag_native", "belum dikerjakan"),
      cell("clipboard_text", "lulus", { route: "ble" }),
      { os: "linux_wayland", role: "both", feature: "file_transfer", route: "lan", status: "lulus" },
    ],
  });
  assert.equal(lbl("controller"), "Belum terverifikasi pada perangkat nyata");
  assert.equal(lbl("auto_accept_files"), "Belum pernah dibangun untuk OS ini");
  assert.equal(lbl("drag_native"), "Belum tersedia untuk OS ini");
  assert.equal(lbl("ble"), ""); // satu-satunya sel route ble lulus
  assert.equal(lbl("wayland"), ""); // sel lulus saja
  assert.ok(q(m, '[data-support="ble"]').hidden);
});

test("unmount bersih: tombol tidak lagi bereaksi", async () => {
  const m = await open();
  const save = q(m, '[data-action="save"]');
  m.panel.unmount();
  save.click();
  await tick();
  assert.equal(setCalls(m).length, 0);
  assert.equal(m.root.children.length, 0);
});

const changed = () => ({ ...rawSettings(), controller: false, clipboard_paused: true, listening: false });

test("W-1: simpan memakai state terbaru, bukan salinan saat mount", async () => {
  const m = await open();
  m.panel.update({ ...m.raw.state, settings: changed() });
  edit(m, "name", "Nama Baru");
  q(m, '[data-action="save"]').click();
  await tick();
  const sent = setCalls(m)[0].args.settings;
  assert.equal(sent.name, "Nama Baru");
  assert.equal(sent.controller, false);
  assert.equal(sent.clipboard_paused, true);
  assert.equal(sent.listening, false);
  assert.equal(sent.version, rawSettings().version);
});

test("W-1: formulir yang belum disunting mengikuti update", async () => {
  const m = await open();
  assert.equal(field(m, "controller").checked, true);
  m.panel.update({ ...m.raw.state, settings: changed() });
  assert.equal(field(m, "controller").checked, false);
  assert.equal(field(m, "listening").checked, false);
});

test("W-1: bidang yang disunting tidak tertimpa, bidang lain mengikuti", async () => {
  const m = await open();
  edit(m, "name", "Suntingan");
  m.panel.update({ ...m.raw.state, settings: { ...changed(), name: "Dari Backend" } });
  assert.equal(field(m, "name").value, "Suntingan");
  assert.equal(field(m, "controller").checked, false);
  q(m, '[data-action="save"]').click();
  await tick();
  const sent = setCalls(m)[0].args.settings;
  assert.equal(sent.name, "Suntingan");
  assert.equal(sent.controller, false);
  // setelah simpan, formulir mengikuti state lagi
  m.panel.update({ ...m.raw.state, settings: { ...changed(), name: "Dari Backend 2" } });
  assert.equal(field(m, "name").value, "Dari Backend 2");
});

test("W-3: tiap kontrol [data-field] punya nama aksesibel dan id unik", async () => {
  const m = await open();
  const labels = m.root.querySelectorAll("label");
  const ids = new Set();
  const nodes = m.root.querySelectorAll("[data-field]");
  assert.ok(nodes.length >= 13);
  for (const n of nodes) {
    const f = n.getAttribute("data-field");
    const id = n.getAttribute("id");
    assert.ok(id, `${f} tanpa id`);
    assert.ok(!ids.has(id), `${id} ganda`);
    ids.add(id);
    let wrapped = false;
    for (let p = n.parent; p; p = p.parent) if (p.tagName === "LABEL") wrapped = true;
    const forLabel = labels.some((l) => l.getAttribute("for") === id && l.textContent.trim() !== "");
    const aria = (n.getAttribute("aria-label") ?? "").trim() !== "";
    assert.ok(wrapped || forLabel || aria, `${f} tanpa label`);
  }
  assert.equal(field(m, "chord_key").getAttribute("aria-label"), "Tombol utama pintasan kembali");
});

// settings_set yang ditahan sampai release() dipanggil.
function holdSave(m) {
  let release;
  const gate = new Promise((r) => { release = r; });
  m.ipc.useFake({ state: m.raw.state, handlers: { ...m.fake.handlers, settings_set: (a) => { m.sent.push(a.settings); return gate; } } });
  m.sent = [];
  return () => release(null);
}

test("R-1: update(state) selama settings_set berjalan tidak ditimpa salinan simpan", async () => {
  const m = await open();
  const release = holdSave(m);
  edit(m, "name", "X");
  q(m, '[data-action="save"]').click();
  await tick();
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), name: "X", clipboard_paused: true } });
  release();
  await tick();
  edit(m, "autostart", true);
  q(m, '[data-action="save"]').click();
  await tick();
  assert.equal(m.sent.length, 2);
  assert.equal(m.sent[1].clipboard_paused, true);
  assert.equal(m.sent[1].autostart, true);
});

test("R-2: suntingan selama settings_set berjalan tidak hilang", async () => {
  const m = await open();
  const release = holdSave(m);
  edit(m, "name", "X");
  q(m, '[data-action="save"]').click();
  await tick();
  edit(m, "name", "Y");
  edit(m, "autostart", true);
  release();
  await tick();
  assert.equal(field(m, "name").value, "Y");
  assert.equal(field(m, "autostart").checked, true);
  assert.match(m.notes.at(-1), /masih perlu disimpan/);
  q(m, '[data-action="save"]').click();
  await tick();
  assert.equal(m.sent[1].autostart, true);
  assert.equal(m.sent[1].name, "Y");
});

test("R-3: ketikan (hanya event input) tidak ditimpa update(state)", async () => {
  const m = await open();
  const n = field(m, "name");
  n.value = "Sedang Mengetik";
  n.dispatch("input");
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), name: "Dari Backend" } });
  assert.equal(field(m, "name").value, "Sedang Mengetik");
});

// ---- WS-40/S3: sakelar eksperimental + keterangan mulai ulang
test("K-26: sakelar wayland, drag_native, ble ada; keterangan perlu mulai ulang; tersimpan lewat settings_set", async () => {
  const m = await open();
  for (const k of ["wayland", "drag_native", "ble"]) assert.ok(field(m, `exp_${k}`), k);
  assert.match(q(m, '[data-role="experimental_restart"]').textContent, /mulai ulang aplikasi/);
  edit(m, "exp_wayland", true);
  edit(m, "exp_ble", false);
  q(m, '[data-action="save"]').click();
  await tick();
  assert.deepEqual(setCalls(m)[0].args.settings.experimental, { drag_native: false, ble: false, wayland: true });
});

// C-4 (review akhir): sakelar tanpa efek dinonaktifkan.
test("C-4: drag_native selalu nonaktif; ble nonaktif hanya bila tidak ada di build", async () => {
  const m = await open();
  const off = (k) => field(m, `exp_${k}`).hasAttribute("disabled") && field(m, `exp_${k}`).getAttribute("aria-disabled") === "true";
  assert.ok(off("drag_native"));
  assert.ok(!off("ble"));
  assert.ok(!off("wayland"));
  const bleCell = (status) => ({ os: "macos", role: "both", feature: "clipboard_text", route: "ble", status });
  m.panel.update({ ...m.raw.state, support: [bleCell("tidak-ada-di-build")] });
  assert.ok(off("ble"));
  assert.equal(q(m, '[data-support="ble"]').textContent, "Tidak disertakan di build ini");
  m.panel.update({ ...m.raw.state, support: [bleCell("menunggu-gerbang")] });
  assert.ok(!off("ble"));
  assert.ok(!field(m, "exp_ble").hasAttribute("aria-disabled"));
  assert.ok(off("drag_native"));
});

// U-1 (review akhir ulang 1): sel BLE `tidak-ada-di-build` tidak boleh mencemari label fitur lain.
test("U-1: tidak-ada-di-build hanya memengaruhi label rute ble", async () => {
  const m = await open();
  const label = (k) => q(m, `[data-support="${k}"]`).textContent;
  const cap = (route, status) => ({ os: "macos", role: "controller", feature: "capture", route, status });
  m.panel.update({ ...m.raw.state, support: [cap("lan", "menunggu-gerbang"), cap("ble", "tidak-ada-di-build")] });
  assert.equal(label("controller"), "Belum terverifikasi pada perangkat nyata");
  assert.equal(label("ble"), "Tidak disertakan di build ini");
});

test("U-1: matriks asli tanpa fitur ble: hanya label ble yang 'Tidak disertakan di build ini'", async () => {
  // Turunan sama dengan desktop/src/cmd_state.rs support_matrix() tanpa fitur `ble`.
  const ipc = (e) =>
    e.code_status === "belum dikerjakan" ? "belum dikerjakan"
      : e.gate_status.startsWith("lulus-gerbang ") ? "lulus"
      : ["adaptor-terkompilasi", "belum dikompilasi"].includes(e.code_status) ? e.code_status
      : "menunggu-gerbang";
  const entries = JSON.parse(fs.readFileSync(path.join(UI_DIR, "..", "support-matrix.json"), "utf8"));
  const support = entries.map((e) => ({
    os: e.os, role: e.role, feature: e.feature, route: e.route,
    status: e.route === "ble" ? "tidak-ada-di-build" : ipc(e),
  }));
  for (const os of ["macos", "windows", "linux"]) {
    const m = await mountPanel("settings", { ctx: { os } });
    await tick();
    m.panel.update({ ...m.raw.state, support });
    for (const k of ["controller", "auto_accept_files", "drag_native", "wayland"]) {
      assert.notEqual(q(m, `[data-support="${k}"]`).textContent, "Tidak disertakan di build ini", `${os}/${k}`);
    }
    assert.equal(q(m, '[data-support="ble"]').textContent, "Tidak disertakan di build ini", os);
  }
});

test("validasi menolak karakter kontrol dan Enter mengirim settings_set", async () => {
  const ok = { name: "a", port: 24832, chord: { ctrl: true, alt: false, shift: false, meta: false, key: "Escape" } };
  assert.ok(validateSettings({ ...ok, name: "Bad\u0007Name" }).errors.name);
  assert.ok(validateSettings({ ...ok, name: "A\nB" }).errors.name);
  const m = await open();
  edit(m, "name", "Nama Enter");
  field(m, "name").dispatch("keydown", { key: "Enter", preventDefault() {} });
  await tick();
  assert.equal(setCalls(m).length, 1);
  assert.equal(setCalls(m)[0].args.settings.name, "Nama Enter");
});
