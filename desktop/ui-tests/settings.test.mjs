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
const waylandCell = status => ({ os: "linux_wayland", role: "controller", feature: "capture", route: "lan", status });
async function linuxWithWayland() {
  const m = await open({ ctx: { os: "linux" } });
  m.panel.update({ ...m.raw.state, support: [waylandCell("adapter-compiled")] });
  assert.ok(!field(m, "exp_wayland").hasAttribute("disabled"));
  return m;
}

test("diagnostics requires a click, confirms copying and handles folder errors privately", async () => {
  const calls = [];
  const m = await open({ctx: {os: "windows", ipc: {async invoke(cmd, args) {
    if (cmd === "settings_get") return rawSettings();
    if (cmd === "copy_diagnostics" || cmd === "open_log_folder") {
      calls.push([cmd, args]);
      if (calls.length > 1) throw new Error("private path");
    }
  }}}});
  const status = q(m, '[data-role="diagnostics-status"]');
  assert.deepEqual(calls, []);
  for (const [cmd, expected] of [["copy_diagnostics", /copied to the clipboard/], ["open_log_folder", /Could not open/], ["copy_diagnostics", /Could not copy/]]) {
    q(m, `[data-action="${cmd}"]`).click();
    await tick();
    assert.deepEqual(calls.at(-1), [cmd, {}]);
    assert.match(status.textContent, expected);
    assert.doesNotMatch(status.textContent, /private path/);
  }
});

test("diagnostics defaults on and saves an explicit opt-out", async () => {
  const m = await open();
  assert.equal(field(m, "diagnostics").checked, true);
  edit(m, "diagnostics", false);
  q(m, '[data-action="save"]').click();
  await tick();
  assert.deepEqual(setCalls(m)[0].args.patch.diagnostics, { before: true, after: false });
});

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

test("settings groups and field descriptions stay associated with the right controls", async () => {
  const m = await open();
  m.panel.update(m.raw.state);
  const byId = id => q(m, `[id="${id}"]`);
  for (const [key, title] of [
    ["name", "This computer"], ["controller", "Mouse and keyboard"],
    ["receive_dir", "Incoming files"], ["exp_ble", "Experimental features"],
  ]) {
    const group = field(m, key).closest("section");
    const heading = byId(group.getAttribute("aria-labelledby"));
    assert.ok(group.contains(heading));
    assert.equal(heading.textContent, title);
  }
  for (const key of ["listening", "autostart", "controller", "shared_pointer", "exp_ble", "auto_accept_files"]) {
    const control = field(m, key);
    const descriptions = control.getAttribute("aria-describedby").split(" ").map(byId);
    for (const note of descriptions) assert.ok(note && control.parent.contains(note), key);
    if (key === "auto_accept_files") assert.ok(descriptions.includes(q(m, '[data-role="accept-warning"]')));
  }
  for (const [key, error] of [["name", "name"], ["port", "port"], ["chord_key", "chord"]]) {
    assert.equal(byId(field(m, key).getAttribute("aria-errormessage")), q(m, `[data-error="${error}"]`));
  }
});

test("the port editor stays tucked away until requested or an invalid port needs attention", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  m.panel.update(m.raw.state);
  const box = field(m, "port").closest("details");
  assert.ok(box && !box.open);
  assert.equal(field(m, "listening").closest("details"), null);
  box.open = true;
  edit(m, "port", "65536");
  box.open = false;
  q(m, '[data-action="save"]').click();
  assert.equal(box.open, true);
  assert.equal(field(m, "port").getAttribute("aria-invalid"), "true");
});

test("pointer help is expandable and shortcut keycaps follow edits, validation and discard", async () => {
  const m = await open({ ctx: { os: "windows" } });
  const help = q(m, '[data-role="shared-pointer-note"]').closest("details");
  assert.equal(help.querySelector("summary").textContent, "Learn more");
  assert.match(help.querySelector("summary").getAttribute("aria-label"), /sharing one pointer/);
  assert.ok(field(m, "shared_pointer").classList.contains("ui-switch"));
  assert.ok(!field(m, "chord_ctrl").classList.contains("ui-switch"));
  const shortcut = field(m, "chord_key").closest("details");
  const keys = () => shortcut.querySelectorAll("kbd").map(k => k.textContent);
  assert.deepEqual(keys(), ["Ctrl", "Alt", "Shift", "Esc"]);
  edit(m, "chord_key", "KeyX");
  edit(m, "chord_meta", true);
  assert.deepEqual(keys(), ["Ctrl", "Alt", "Shift", "Win", "X"]);
  assert.match(shortcut.querySelector("summary").getAttribute("aria-label"), /Shift \+ Win \+ X/);
  for (const mod of ["ctrl", "alt", "meta"]) edit(m, "chord_" + mod, false);
  shortcut.open = false;
  q(m, '[data-action="save"]').click();
  assert.equal(shortcut.open, true, "the invalid shortcut is visible before focus moves");
  assert.equal(field(m, "chord_key").getAttribute("aria-invalid"), "true");
  q(m, '[data-action="discard"]').click();
  assert.deepEqual(keys(), ["Ctrl", "Alt", "Shift", "Esc"]);
  assert.equal(err(m, "chord"), "");
  assert.ok(!field(m, "chord_key").hasAttribute("aria-invalid"));
  assert.equal(setCalls(m).length, 0);
});

test("Windows paths are shortened only for display and the exact selection survives saving", async () => {
  const m = await open({ ctx: { os: "windows" } });
  const device = String.raw`\\?\Volume{ABC}\Folder`;
  const drive = String.raw`\\?\C:\Users\Alex\Downloads\Inbox`;
  const unc = String.raw`\\?\UNC\desktop\shared\Inbox`;
  const folder = field(m, "receive_dir");
  const load = receive_dir => m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), receive_dir } });
  load(device);
  assert.equal(folder.textContent, device);
  load(drive);
  assert.equal(folder.textContent, String.raw`C:\Users\Alex\Downloads\Inbox`);
  assert.equal(folder.getAttribute("data-tooltip"), drive);
  m.ipc.useFake({ state: m.raw.state, handlers: {
    ...m.fake.handlers, pick_receive_dir: () => ({ path: unc, label: "Inbox" }),
  } });
  q(m, '[data-action="pick-dir"]').click();
  await tick();
  assert.equal(folder.textContent, String.raw`\\desktop\shared\Inbox`);
  assert.equal(folder.getAttribute("data-tooltip"), unc);
  q(m, '[data-action="save"]').click();
  await tick();
  assert.deepEqual(setCalls(m)[0].args.patch.receive_dir, { before: drive, after: unc });
});

test("only unavailable experiments collapse and a support refresh preserves the disclosure", async () => {
  const m = await linuxWithWayland();
  assert.match(q(m, '[id="settings-startup-note"]').textContent, /Without a tray.*quits/);
  const details = field(m, "exp_drag_native").closest("details");
  const restart = q(m, '[data-role="experimental_restart"]');
  assert.ok(details && !details.open && !restart.hidden);
  assert.equal(field(m, "exp_ble").closest("details"), null);
  assert.equal(field(m, "exp_wayland").closest("details"), null);
  details.open = true;
  m.panel.update({ ...m.raw.state, support: [
    { os: "linux", route: "ble", status: "not-in-build" }, waylandCell("not-in-build"),
  ] });
  assert.ok(details.open && restart.hidden);
  assert.equal(details.querySelector("summary").textContent, "Unavailable features (3)");
  for (const key of ["ble", "wayland", "drag_native"]) {
    assert.ok(details.contains(field(m, "exp_" + key)));
    assert.ok(field(m, "exp_" + key).hasAttribute("disabled"));
    assert.ok(details.querySelector(`[data-support="${key}"]`).textContent);
  }
  m.panel.update({ ...m.raw.state, support: [waylandCell("passed")] });
  assert.ok(!details.contains(field(m, "exp_wayland")) && !restart.hidden);
  assert.equal(m.root.querySelectorAll('[data-field="exp_wayland"]').length, 1);
});

test("discard restores the newest snapshot and clears errors, folder changes and stale confirmations", async () => {
  let message;
  const m = await open({ ctx: { os: "macos", toast: text => {
    message = text;
    return () => { message = ""; };
  } } });
  const discard = q(m, '[data-action="discard"]');
  const save = q(m, '[data-action="save"]');
  assert.ok(discard.hidden);
  m.ipc.useFake({ state: m.raw.state, handlers: {
    ...m.fake.handlers, pick_receive_dir: () => ({ path: "/tmp/other" }),
  } });
  q(m, '[data-action="pick-dir"]').click();
  await tick();
  edit(m, "name", "Draft");
  edit(m, "port", "0");
  save.click();
  assert.match(err(m, "port"), /1 to 65535/);
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), name: "New", receive_dir: "/tmp/new" } });
  m.doc.activeElement = discard;
  save.focus = () => { m.doc.activeElement = save; };
  discard.click();
  assert.equal(message, "Changes discarded.");
  assert.equal(m.doc.activeElement, save);
  assert.equal(field(m, "name").value, "New");
  assert.equal(field(m, "receive_dir").textContent, "/tmp/new");
  assert.equal(err(m, "port"), "");
  assert.ok(discard.hidden && q(m, '[data-role="port-note"]').hidden);
  assert.equal(setCalls(m).length, 0);
  edit(m, "name", "Final");
  assert.equal(message, "");
  save.click();
  await tick();
  assert.equal(message, "Settings saved.");
  assert.deepEqual(setCalls(m)[0].args.patch, { name: { before: "New", after: "Final" } });
  edit(m, "name", "Later");
  assert.equal(message, "");
});

test("discard cannot race a pending save and restores its confirmed result before the snapshot", async () => {
  const m = await open();
  const release = holdSave(m);
  const save = q(m, '[data-action="save"]');
  const discard = q(m, '[data-action="discard"]');
  edit(m, "name", "Committed");
  save.click();
  save.click();
  assert.equal(save.getAttribute("aria-busy"), "true");
  assert.ok(discard.disabled);
  edit(m, "name", "Next");
  discard.click();
  assert.equal(field(m, "name").value, "Next");
  release();
  await tick();
  assert.equal(m.sent.length, 1);
  assert.ok(!save.hasAttribute("aria-busy") && !discard.disabled);
  discard.click();
  assert.equal(field(m, "name").value, "Committed");
  assert.ok(discard.hidden);
});

test("pemeriksaan saat aplikasi dibuka membutuhkan klik untuk memasang dan kembali ke periksa saat versi berubah", async () => {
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
  assert.equal(q(m, '[data-role="app-version"]').textContent, "Version 0.1.4");
  assert.equal(button.hidden, false);
  assert.equal(button.textContent, "Install version 0.1.5");
  assert.deepEqual(attempts, []);
  button.click();
  await tick();
  assert.deepEqual(attempts, ["0.1.5"]);
  assert.equal(button.textContent, "Check for updates");
  assert.equal(button.hasAttribute("aria-disabled"), false);
  button.click();
  await tick();
  assert.equal(button.textContent, "Install version 0.1.5");
  assert.deepEqual(attempts, ["0.1.5"]);
});

test("Local builds show the installed version and why updates are disabled together", async t => {
  const m = await open({ ctx: { os: "windows", ipc: { async invoke(cmd) {
    if (cmd === "settings_get") return rawSettings();
    if (cmd === "app_update_info") return { version: "1.0.0-local", enabled: false, reason: "Manual updates only." };
  } } } });
  t.after(() => m.panel.unmount());
  assert.equal(q(m, '[data-role="app-version"]').textContent, "Version 1.0.0-local · Manual updates only.");
  assert.ok(q(m, '[data-action="app-update"]').hidden);
  assert.ok(q(m, '[id="settings-auto-update"]').parent.hidden);
  assert.equal(q(m, '[data-role="app-update-status"]').textContent, "");
});

test("macOS checks on launch even with a legacy auto-install preference", async () => {
  const doc = createDocument(["settings"]);
  doc.defaultView = { localStorage: { getItem: () => "true" } };
  const root = doc.querySelector('[data-panel="settings"]');
  const calls = [];
  const panel = mod.mount(root, { os: "macos", ipc: { async invoke(cmd) {
    calls.push(cmd);
    if (cmd === "settings_get") return rawSettings();
    if (cmd === "app_update_info") return { version: "1", enabled: true };
    if (cmd === "app_update_check") return "2";
  } } });
  await tick();
  assert.ok(calls.includes("app_update_check"));
  assert.ok(!calls.includes("app_update_install"));
  assert.ok(root.querySelector('[id="settings-auto-update"]').parent.hidden);
  panel.unmount();
});

test("progres unduhan ditampilkan dan pengaturan kembali dapat disunting jika pemasangan gagal", async () => {
  const env = await mountPanel("settings");
  const fake = {
    ...env.fake,
    handlers: {
      ...env.fake.handlers,
      app_update_info: () => ({ version: "0.1.4", enabled: true }),
      app_update_check: () => "0.1.5",
      app_update_install: () => {
        env.ipc.emit("tetituts://app-update-progress", { phase: "downloading", downloaded: 5, total: null });
        return installation;
      },
    },
  };
  let fail;
  const installation = new Promise((_, reject) => { fail = reject; });
  env.panel.unmount();
  env.ipc.useFake(fake);
  env.ctx.state.reset();
  const panel = mod.mount(env.root, env.ctx);
  await tick();
  const button = q(env, '[data-action="app-update"]');
  const progress = q(env, "progress");
  const status = q(env, '[data-role="app-update-status"]');
  const name = field(env, "name");
  button.click();
  await tick();
  assert.ok(!progress.parent.hidden);
  assert.ok(!progress.hasAttribute("value"));
  assert.ok(name.hasAttribute("disabled"));
  panel.update(env.raw.state);
  assert.ok(field(env, "exp_ble").hasAttribute("disabled"));
  env.ipc.emit("tetituts://app-update-progress", { phase: "downloading", downloaded: 50, total: 100 });
  assert.equal(progress.getAttribute("value"), "50");
  env.ipc.emit("tetituts://app-update-progress", { phase: "installing", downloaded: 100, total: 100 });
  assert.match(status.textContent, /Installing version 0.1.5/);
  assert.ok(progress.parent.hidden);
  fail(new Error("Koneksi terputus."));
  await tick();
  assert.match(status.textContent, /Could not install/);
  assert.equal(button.getAttribute("aria-disabled"), null);
  assert.equal(button.textContent, "Install version 0.1.5");
  assert.ok(!name.hasAttribute("disabled"));
  assert.ok(field(env, "exp_drag_native").hasAttribute("disabled"));
  panel.unmount();
});

test("cadangan state.settings bila settings_get gagal", async () => {
  const raw = readRawFixtures();
  delete raw.events.settings; // tanpa handler -> belum_tersedia
  raw.state.settings = { ...rawSettings(), name: "Dari State" };
  const m = await open({ raw, ctx: { os: "macos", state: { get: () => raw.state } } });
  assert.equal(field(m, "name").value, "Dari State");
});

test("simpan mengirim hanya suntingan beserta nilai asalnya", async () => {
  const m = await linuxWithWayland();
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
    patch: {
      name: { before: rawSettings().name, after: "Laptop Baru" },
      port: { before: rawSettings().port, after: 30000 },
      auto_accept_files: { before: false, after: true },
      chord: { before: rawSettings().chord, after: { ctrl: true, alt: true, shift: true, meta: true, key: "KeyQ" } },
      exp_wayland: { before: false, after: true },
    },
  });
  assert.match(q(m, '[data-role="saved"]').textContent, /Settings saved/);
});

test("validasi: nama kosong, port tak sah, chord tak sah, tanpa invoke", async () => {
  const m = await open();
  const save = () => { q(m, '[data-action="save"]').click(); return tick(); };
  edit(m, "name", "   ");
  await save();
  assert.match(err(m, "name"), /Enter a device name/);
  edit(m, "name", "x".repeat(64));
  await save();
  assert.match(err(m, "name"), /63 bytes or less/);
  edit(m, "name", "ok");
  for (const p of ["0", "65536", "abc", "", "80.5"]) {
    edit(m, "port", p);
    await save();
    assert.match(err(m, "port"), /1 to 65535/, p);
  }
  edit(m, "port", "80");
  for (const k of ["ctrl", "alt", "shift", "meta"]) edit(m, `chord_${k}`, false);
  await save();
  assert.match(err(m, "chord"), /Ctrl, Alt\/Option, or Cmd\/Win/);
  // Shift saja akan memakan ketikan huruf besar di perangkat tujuan.
  edit(m, "chord_shift", true);
  await save();
  assert.match(err(m, "chord"), /Shift alone/);
  edit(m, "chord_shift", false);
  edit(m, "chord_ctrl", true);
  edit(m, "chord_key", "Foo");
  await save();
  assert.match(err(m, "chord"), /main key/);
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
  assert.equal(chordValid({ ...c("KeyA", false), shift: true }), false, "Shift alone");
  assert.equal(chordValid({ ...c("KeyA", false), shift: true, alt: true }), true);
  assert.equal(chordValid({ ...c("KeyA", false), meta: true }), true);
  assert.equal(chordValid(null), false);
});

test("pick_receive_dir sukses mengubah folder, batal tidak berubah", async () => {
  let reply = { path: "/tmp/terima", label: "Accept" };
  const m2 = await open();
  m2.ipc.useFake({ state: m2.raw.state, handlers: { ...m2.fake.handlers, pick_receive_dir: () => reply } });
  q(m2, '[data-action="pick-dir"]').click();
  await tick();
  assert.match(field(m2, "receive_dir").textContent, /Accept.*\/tmp\/terima/);
  q(m2, '[data-action="save"]').click();
  await tick();
  assert.equal(setCalls(m2)[0].args.patch.receive_dir.after, "/tmp/terima");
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
  edit(m, "port", "24833");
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
  assert.equal(lbl("controller"), "Experimental");
  assert.equal(lbl("ble"), "Experimental");
  const badge = q(m, '[data-support="ble"]');
  assert.equal(badge.getAttribute("tabindex"), "0");
  assert.match(badge.getAttribute("aria-label"), /Unverified on physical devices/);
  assert.match(badge.getAttribute("data-tooltip"), /Unverified on physical devices/);
  const cell = (feature, status, extra = {}) => ({ os: "macos", role: "both", feature, route: "lan", status, ...extra });
  m.panel.update({
    ...m.raw.state,
    support: [
      { os: "macos", role: "controller", feature: "capture", route: "lan", status: "pending-validation" },
      cell("file_transfer", "adapter-compiled"),
      cell("drag_native", "not-implemented"),
      cell("clipboard_text", "passed", { route: "ble" }),
      { os: "linux_wayland", role: "both", feature: "file_transfer", route: "lan", status: "passed" },
    ],
  });
  assert.equal(lbl("controller"), "Experimental");
  assert.equal(lbl("auto_accept_files"), "No verified build for this operating system");
  assert.equal(lbl("drag_native"), "Unavailable on this operating system");
  assert.equal(lbl("ble"), ""); // satu-satunya sel route ble lulus
  assert.equal(lbl("wayland"), "Only available on Linux");
  assert.ok(q(m, '[data-support="ble"]').hidden);
  assert.ok(!badge.hasAttribute("data-tooltip") && !badge.hasAttribute("tabindex"));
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
  assert.deepEqual(setCalls(m)[0].args, {
    patch: { name: { before: rawSettings().name, after: "Nama Baru" } },
  });
});

test("konflik mempertahankan draf dan percobaan ulang memakai nilai terbaru", async () => {
  const m = await open();
  let attempts = 0;
  const current = { ...changed(), name: "External" };
  m.ipc.useFake({ state: m.raw.state, handlers: { ...m.fake.handlers, settings_set: () => {
    if (++attempts === 1) throw { code: "settings_conflict", message: "Review edits." };
    return { settings_rev: 4, settings: { ...current, name: "Draft", listening: true } };
  } } });
  edit(m, "name", "Draft");
  m.panel.update({ ...m.raw.state, settings: current, settings_rev: 3 });
  q(m, '[data-action="save"]').click();
  await tick();
  assert.match(err(m, "form"), /Review edits/);
  assert.equal(field(m, "name").value, "Draft");
  assert.deepEqual(setCalls(m)[0].args.patch.name, { before: rawSettings().name, after: "Draft" });
  q(m, '[data-action="save"]').click();
  await tick();
  assert.deepEqual(setCalls(m)[1].args.patch.name, { before: "External", after: "Draft" });
  m.panel.update({ ...m.raw.state, settings: current, settings_rev: 3 });
  assert.equal(field(m, "name").value, "Draft");
  assert.equal(field(m, "listening").checked, true);
});

test("W-1: formulir yang belum disunting mengikuti update", async () => {
  const m = await open();
  assert.equal(field(m, "controller").checked, true);
  m.panel.update({ ...m.raw.state, settings: changed() });
  assert.equal(field(m, "controller").checked, false);
  assert.equal(field(m, "listening").checked, false);
});

test("a matching external setting clears the draft so a later change cannot be undone by another save", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  const snapshot = (controller, settings_rev) =>
    m.panel.update({ ...m.raw.state, settings_rev, settings: { ...rawSettings(), controller } });
  edit(m, "controller", false);
  snapshot(false, 2);
  assert.ok(q(m, '[data-role="dirty-note"]').hidden);
  snapshot(true, 3);
  assert.equal(field(m, "controller").checked, true);
  assert.ok(q(m, '[data-role="dirty-note"]').hidden);
  edit(m, "name", "Upstairs");
  q(m, '[data-action="save"]').click();
  await tick();
  assert.deepEqual(setCalls(m)[0].args.patch, { name: { before: rawSettings().name, after: "Upstairs" } });
});

test("W-1: bidang yang disunting tidak tertimpa, bidang lain mengikuti", async () => {
  const m = await open();
  edit(m, "name", "Suntingan");
  m.panel.update({ ...m.raw.state, settings: { ...changed(), name: "Dari Backend" } });
  assert.equal(field(m, "name").value, "Suntingan");
  assert.equal(field(m, "controller").checked, false);
  q(m, '[data-action="save"]').click();
  await tick();
  assert.deepEqual(setCalls(m)[0].args, {
    patch: { name: { before: rawSettings().name, after: "Suntingan" } },
  });
  // setelah simpan, formulir mengikuti state lagi
  m.panel.update({ ...m.raw.state, settings: { ...changed(), name: "Dari Backend 2" } });
  assert.equal(field(m, "name").value, "Dari Backend 2");
});

test("pointer bersama: mati bila bidang tak ada, berlabel dan berketerangan, tersimpan hanya saat disunting", async () => {
  const m = await open();
  const cb = field(m, "shared_pointer");
  assert.equal(cb.checked, false);
  assert.equal(q(m, 'label[for="settings-shared_pointer"]').textContent, "Share one pointer across devices");
  const note = q(m, '[data-role="shared-pointer-note"]');
  const badge = q(m, '[data-support="shared_pointer"]');
  assert.equal(badge.textContent, "Experimental");
  assert.equal(badge.getAttribute("aria-label"), "Experimental. Unverified on physical devices.");
  assert.equal(badge.getAttribute("tabindex"), "0");
  assert.equal(cb.getAttribute("aria-describedby"), [badge.getAttribute("id"), note.getAttribute("id")].join(" "));
  assert.match(note.textContent, /^Only one cursor stays visible/);
  assert.match(note.textContent, /every device, pair every device with every other, and allow control in both directions\./);
  assert.match(note.textContent, /Broadcast.*several computers/);
  assert.ok(!cb.hasAttribute("disabled"));
  edit(m, "shared_pointer", true);
  q(m, '[data-action="save"]').click();
  await tick();
  assert.deepEqual(setCalls(m)[0].args, { patch: { shared_pointer: { before: false, after: true } } });
  // Snapshot yang memuat bidang itu mengisi sakelar pada panel yang belum disunting.
  const other = await open();
  other.panel.update({ ...other.raw.state, settings: { ...rawSettings(), shared_pointer: true } });
  assert.equal(field(other, "shared_pointer").checked, true);
});

test("pointer bersama di Linux: sakelar nonaktif dengan keterangan, kecuali sudah menyala", async () => {
  const m = await mountPanel("settings", { ctx: { os: "linux" } });
  await tick();
  const cb = field(m, "shared_pointer");
  assert.ok(cb.hasAttribute("disabled"));
  const note = q(m, '[data-role="shared-pointer-note"]');
  assert.equal(note.textContent, "Not supported on Linux yet.");
  assert.equal(cb.getAttribute("aria-describedby"), note.getAttribute("id"));
  // Sudah menyala (berkas setelan dari OS lain): tetap bisa dimatikan.
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), shared_pointer: true } });
  assert.equal(cb.checked, true);
  assert.ok(!cb.hasAttribute("disabled"));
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
  assert.equal(field(m, "chord_key").getAttribute("aria-label"), "Main key for the return shortcut");
});

// settings_set yang ditahan sampai release() dipanggil.
function holdSave(m) {
  let release;
  const gate = new Promise((r) => { release = r; });
  m.ipc.useFake({ state: m.raw.state, handlers: { ...m.fake.handlers, settings_set: (a) => { m.sent.push(a.patch); return gate; } } });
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
  assert.deepEqual(m.sent[1], { autostart: { before: false, after: true } });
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
  assert.match(q(m, '[data-role="saved"]').textContent, /still have unsaved changes/);
  q(m, '[data-action="save"]').click();
  await tick();
  assert.deepEqual(m.sent[1], {
    autostart: { before: false, after: true },
    name: { before: "X", after: "Y" },
  });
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
  const m = await linuxWithWayland();
  for (const k of ["wayland", "drag_native", "ble"]) assert.ok(field(m, `exp_${k}`), k);
  assert.match(q(m, '[data-role="experimental_restart"]').textContent, /restart the app/);
  edit(m, "exp_wayland", true);
  edit(m, "exp_ble", false);
  q(m, '[data-action="save"]').click();
  await tick();
  assert.deepEqual(setCalls(m)[0].args.patch, { exp_ble: { before: true, after: false }, exp_wayland: { before: false, after: true } });
});

test("a Bluetooth-only build keeps file transfers available in a Wayland session", async () => {
  const m = await open({ ctx: { os: "linux" } });
  const s = structuredClone(m.raw.state);
  s.backends = { session: "wayland", ble: true, wayland: false, caps: [], radio: { scan: "idle", advertising: "active" } };
  s.support = [waylandCell("not-in-build"), { ...waylandCell("not-in-build"), route: "ble" },
    { os: "linux_wayland", route: "ble", feature: "file_transfer", status: "pending-validation" },
    { os: "linux_wayland", route: "lan", feature: "drop_zone", status: "pending-validation" }];
  m.panel.update(s);
  assert.ok(field(m, "exp_wayland").hasAttribute("disabled"));
  assert.ok(!field(m, "exp_ble").hasAttribute("disabled"));
  assert.ok(!field(m, "exp_drag_native").hasAttribute("disabled"));
  assert.equal(q(m, '[data-support="ble"]').textContent, "Experimental");
  assert.equal(q(m, '[data-support="controller"]').textContent, "Unavailable in this build");
});

// C-4 (review akhir): sakelar tanpa efek dinonaktifkan.
test("Bluetooth distinguishes failed searches from advertising without retrying either role", async () => {
  const m = await open({ ctx:{os:"linux"} });
  const s = structuredClone(m.raw.state);
  s.settings.experimental.ble = true;
  s.support = [{ os:"linux", route:"ble", status:"pending-validation" }];
  const state = (scan, advertising) => {
    m.panel.update({ ...s, backends:{ session:"x11", ble:true, radio:{ scan, advertising } } });
    return q(m, '[data-role="ble-hint"]').textContent;
  };
  assert.match(state("unsupported","active"), /Discoverable.*scanning is unavailable/);
  assert.match(state("permission_denied","active"), /Allow Bluetooth access/);
  assert.match(state("unsupported","unsupported"), /local network/);
  assert.doesNotMatch(state("unsupported","unsupported"), /searching from this computer/);
  assert.match(state("active","unsupported"), /searching from this computer/);
  assert.match(state("idle","active"), /Discoverable.*Open Network/);
  assert.equal(m.ipc.calls().filter(c => c.cmd.startsWith("ble_")).length, 0);
  m.panel.unmount();
});

test("current desktop session controls available backends, permissions and restart", async () => {
  const m = await open();
  const s = structuredClone(m.raw.state);
  s.support = [waylandCell("pending-validation"),
    { os: "linux_wayland", route: "ble", status: "pending-validation" },
    { os: "linux", route: "ble", status: "pending-validation" },
    { os: "macos", route: "ble", status: "not-in-build" }];
  s.backends = { session: "x11", ble: false, wayland: false, radio: null, caps: [] };
  s.settings.experimental.ble = true;
  m.panel.update(s);
  assert.ok(field(m, "exp_wayland").hasAttribute("disabled"));
  assert.match(q(m, '[data-support="wayland"]').textContent, /Wayland session/);
  assert.ok(!field(m, "exp_drag_native").hasAttribute("disabled"));
  assert.ok(!field(m, "exp_ble").hasAttribute("disabled"));
  const restart = q(m, '[data-action="restart-backends"]');
  assert.equal(restart.hidden, false);
  edit(m, "exp_drag_native", true);
  assert.ok(restart.disabled);
  restart.click();
  assert.equal(m.ipc.calls().filter(c => c.cmd === "app_relaunch").length, 0);
  edit(m, "exp_drag_native", false);
  restart.click();
  await tick();
  assert.equal(m.ipc.calls().filter(c => c.cmd === "app_relaunch").length, 1);
  s.backends = { session: "wayland", ble: true, wayland: true,
    radio: { advertising: "unsupported" }, caps: ["control_target", "clip_text"] };
  s.settings.experimental.wayland = true;
  m.panel.update(s);
  assert.equal(restart.hidden, true);
  assert.ok(!field(m, "exp_wayland").hasAttribute("disabled"));
  assert.match(q(m, '[data-role="wayland-hint"]').textContent, /capture unavailable, remote input ready, text clipboard available/);
  assert.match(q(m, '[data-role="ble-hint"]').textContent, /searching from this computer/);
  s.backends.caps = ["control_source"];
  m.panel.update(s);
  assert.ok(!restart.hidden && !restart.disabled);
  assert.match(q(m, '[data-role="experimental_restart"]').textContent, /request access again/);
  assert.equal(m.ipc.calls().filter(c => c.cmd === "app_relaunch").length, 1);
  s.backends.caps.push("control_target", "clip_text");
  m.panel.update(s);
  assert.ok(restart.hidden);
  m.panel.unmount();
});

test("legacy state without session capabilities keeps device targeting disabled", async () => {
  const m = await open();
  const off = (k) => field(m, `exp_${k}`).hasAttribute("disabled") && field(m, `exp_${k}`).getAttribute("aria-disabled") === "true";
  assert.ok(off("drag_native"));
  assert.ok(!off("ble"));
  assert.ok(off("wayland"));
  const bleCell = (status) => ({ os: "macos", role: "both", feature: "clipboard_text", route: "ble", status });
  m.panel.update({ ...m.raw.state, support: [bleCell("not-in-build")] });
  assert.ok(off("ble"));
  assert.equal(q(m, '[data-support="ble"]').textContent, "Unavailable in this build");
  m.panel.update({ ...m.raw.state, support: [bleCell("pending-validation")] });
  assert.ok(!off("ble"));
  assert.ok(!field(m, "exp_ble").hasAttribute("aria-disabled"));
  assert.ok(off("drag_native"));
});

// U-1 (review akhir ulang 1): sel BLE `not-in-build` tidak boleh mencemari label fitur lain.
test("U-1: tidak-ada-di-build hanya memengaruhi label rute ble", async () => {
  const m = await open();
  const label = (k) => q(m, `[data-support="${k}"]`).textContent;
  const cap = (route, status) => ({ os: "macos", role: "controller", feature: "capture", route, status });
  m.panel.update({ ...m.raw.state, support: [cap("lan", "pending-validation"), cap("ble", "not-in-build")] });
  assert.equal(label("controller"), "Experimental");
  assert.equal(label("ble"), "Unavailable in this build");
});

test("U-1: matriks asli tanpa fitur ble: hanya label ble yang 'Unavailable in this build'", async () => {
  // Turunan sama dengan desktop/src/support.rs support_matrix() tanpa fitur `ble`.
  const ipc = (e) =>
    e.code_status === "not-implemented" ? "not-implemented"
      : e.gate_status.startsWith("validation-passed ") ? "passed"
      : ["adapter-compiled", "not-compiled"].includes(e.code_status) ? e.code_status
      : "pending-validation";
  const entries = JSON.parse(fs.readFileSync(path.join(UI_DIR, "..", "support-matrix.json"), "utf8"));
  const support = entries.map((e) => ({
    os: e.os, role: e.role, feature: e.feature, route: e.route,
    status: e.route === "ble" ? "not-in-build" : ipc(e),
  }));
  for (const os of ["macos", "windows", "linux"]) {
    const m = await mountPanel("settings", { ctx: { os } });
    await tick();
    m.panel.update({ ...m.raw.state, support });
    for (const k of ["controller", "auto_accept_files", "drag_native", "wayland"]) {
      assert.notEqual(q(m, `[data-support="${k}"]`).textContent, "Unavailable in this build", `${os}/${k}`);
    }
    assert.equal(q(m, '[data-support="ble"]').textContent, "Unavailable in this build", os);
  }
});

test("Clean settings, IME confirmation and repeated Enter never save an edit", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  const save = q(m, '[data-action="save"]');
  assert.equal(save.getAttribute("aria-disabled"), "true");
  save.click();
  edit(m, "port", "024832");
  field(m, "port").dispatch("keydown", { key: "Enter" });
  edit(m, "name", "New device");
  assert.ok(!save.hasAttribute("aria-disabled"));
  for (const k of ["port", "name"]) {
    for (const event of [{ isComposing: true }, { repeat: true }, { keyCode: 229 }]) {
      field(m, k).dispatch("keydown", { key: "Enter", ...event, preventDefault() { assert.fail("IME or repeat was intercepted"); } });
    }
  }
  await tick();
  assert.equal(setCalls(m).length, 0);
  save.click();
  await tick();
  assert.deepEqual(setCalls(m)[0].args.patch, { name: { before: rawSettings().name, after: "New device" } });
  assert.equal(save.getAttribute("aria-disabled"), "true");
  save.click();
  assert.equal(setCalls(m).length, 1);
});

test("validasi menolak karakter kontrol dan Enter mengirim settings_set", async () => {
  const ok = { name: "a", port: 24832, chord: { ctrl: true, alt: false, shift: false, meta: false, key: "Escape" } };
  assert.ok(validateSettings({ ...ok, name: "Bad\u0007Name" }).errors.name);
  assert.ok(validateSettings({ ...ok, name: "A\nB" }).errors.name);
  assert.ok(validateSettings({ ...ok, name: "A\u009fB" }).errors.name);
  const m = await open();
  edit(m, "name", "Nama Enter");
  field(m, "name").dispatch("keydown", { key: "Enter", preventDefault() {} });
  await tick();
  assert.equal(setCalls(m).length, 1);
  assert.equal(setCalls(m)[0].args.patch.name.after, "Nama Enter");
});

// ---- audit UI/UX 2 ----
test("perubahan belum disimpan dan pergantian port terlihat di dekat kontrolnya", async () => {
  const m = await open();
  const dirty = q(m, '[data-role="dirty-note"]');
  const portNote = q(m, '[data-role="port-note"]');
  assert.ok(dirty.hidden && portNote.hidden);
  edit(m, "name", "New name");
  assert.ok(!dirty.hidden);
  assert.equal(q(m, '[data-action="save"]').getAttribute("aria-describedby"), "settings-dirty-note");
  assert.ok(portNote.hidden, "port tidak disentuh");
  edit(m, "port", "25000");
  assert.ok(!portNote.hidden);
  assert.equal(field(m, "port").getAttribute("aria-describedby"), "settings-port-note");
  edit(m, "port", String(rawSettings().port));
  assert.ok(portNote.hidden, "port kembali ke nilai tersimpan");
  edit(m, "name", rawSettings().name);
  assert.ok(dirty.hidden, "semua nilai kembali ke yang tersimpan: tidak ada perubahan");
  assert.ok(!q(m, '[data-action="save"]').hasAttribute("data-dirty"));
  // Port yang sudah dikembalikan tidak lagi dianggap suntingan: pembaruan dari luar diikuti.
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), port: 30112 } });
  assert.equal(field(m, "port").value, "30112");
  assert.ok(dirty.hidden && portNote.hidden);
  // Nol di depan: nilai yang disimpan sama, jadi bukan pergantian port.
  edit(m, "port", "030112");
  assert.ok(portNote.hidden && dirty.hidden);
  edit(m, "port", "30112");
  edit(m, "name", "New name");
  q(m, '[data-action="save"]').click();
  await tick();
  assert.ok(dirty.hidden);
  assert.ok(!q(m, '[data-action="save"]').hasAttribute("aria-describedby"));
});

test("memilih kembali folder tersimpan tidak menimpa folder baru dari luar", async () => {
  const m = await open();
  const saved = rawSettings().receive_dir;
  m.ipc.useFake({ state: m.raw.state, handlers: { pick_receive_dir: () => ({ path: saved, label: "x" }), settings_set: () => undefined } });
  q(m, '[data-action="pick-dir"]').click();
  await tick();
  assert.ok(q(m, '[data-role="dirty-note"]').hidden);
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), receive_dir: "/review/new" } });
  q(m, '[data-action="save"]').click();
  await tick();
  assert.equal(setCalls(m).length, 0);
  assert.equal(field(m, "receive_dir").textContent, "/review/new");
});

test("memilih kembali folder tersimpan selama Simpan berjalan tidak menimpa folder baru", async () => {
  const m = await open();
  const saved = rawSettings().receive_dir;
  let release;
  m.ipc.useFake({ state: m.raw.state, handlers: {
    pick_receive_dir: () => ({ path: saved, label: "x" }),
    settings_set: () => (release ? undefined : new Promise((r) => { release = r; })),
  } });
  edit(m, "name", "New name");
  q(m, '[data-action="save"]').click();
  q(m, '[data-action="pick-dir"]').click();
  await tick();
  release();
  await tick();
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), name: "New name", receive_dir: "/review/new" } });
  edit(m, "name", "Nama lain");
  q(m, '[data-action="save"]').click();
  await tick();
  assert.equal(setCalls(m).at(-1).args.patch.receive_dir, undefined);
});

test("pilihan folder terakhir selama Simpan tidak hilang oleh snapshot di tengah IPC", async () => {
  const m = await open();
  const a = rawSettings().receive_dir;
  let pickPath = "/review/B";
  let release;
  m.ipc.useFake({ state: m.raw.state, handlers: {
    pick_receive_dir: () => ({ path: pickPath, label: "x" }),
    settings_set: () => new Promise((r) => { release = r; }),
  } });
  q(m, '[data-action="pick-dir"]').click(); // A -> B
  await tick();
  q(m, '[data-action="save"]').click(); // mengirim B
  pickPath = a;
  q(m, '[data-action="pick-dir"]').click(); // kembali ke A selagi IPC berjalan
  await tick();
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), receive_dir: a } }); // snapshot lama
  release();
  await tick();
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), receive_dir: "/review/B" } });
  assert.ok(!q(m, '[data-role="dirty-note"]').hidden, "pilihan A masih perubahan yang belum disimpan");
  assert.match(q(m, '[data-field="receive_dir"]').textContent, new RegExp(a.replace(/[/.]/g, "\\$&")));
});

test("snapshot lama selama Simpan tidak membuat pilihan baru dianggap tersimpan atau membuka pemasangan pembaruan", async () => {
  const m = await open();
  const a = rawSettings().receive_dir;
  let pickPath = "/review/B";
  let release;
  m.ipc.useFake({ state: m.raw.state, handlers: {
    pick_receive_dir: () => ({ path: pickPath, label: "x" }),
    settings_set: () => new Promise((r) => { release = r; }),
  } });
  q(m, '[data-action="pick-dir"]').click(); // A -> B
  await tick();
  q(m, '[data-action="save"]').click(); // mengirim B
  pickPath = a;
  q(m, '[data-action="pick-dir"]').click(); // kembali ke A selagi IPC berjalan
  await tick();
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), receive_dir: a } }); // snapshot lama
  release();
  await tick();
  // Sebelum snapshot B tiba: A tetap perubahan yang belum disimpan.
  assert.ok(!q(m, '[data-role="dirty-note"]').hidden);
  assert.match(q(m, '[data-role="saved"]').textContent, /still have unsaved changes/);
});

// IPC palsu untuk skenario Simpan + pemasangan pembaruan; `hold.settings` menunda settings_set.
function updateIpc(installs, hold = {}) {
  return { async invoke(cmd, args) {
    if (cmd === "settings_get") return hold.get ? hold.get : rawSettings();
    if (cmd === "settings_set") return hold.settings ? hold.settings : undefined;
    if (cmd === "app_update_info") return { version: "0.1.4", enabled: true };
    if (cmd === "app_update_check") return "0.1.5";
    if (cmd === "app_update_install") { installs.push(args.version); return undefined; }
    return undefined;
  } };
}
async function clickInstall(m) {
  const b = q(m, '[data-action="app-update"]');
  b.click();
  await tick();
}

test("discard clears the stale update warning without triggering installation", async () => {
  const installs = [];
  const m = await open({ ctx: { os: "macos", ipc: updateIpc(installs) } });
  const status = q(m, '[data-role="app-update-status"]');
  edit(m, "name", "Draft");
  await clickInstall(m);
  assert.match(status.textContent, /Save or discard/);
  q(m, '[data-action="discard"]').click();
  assert.match(status.textContent, /Version 0\.1\.5 is available/);
  assert.deepEqual(installs, []);
});

test("suntingan selama Simpan tetap perubahan sampai dan sesudah snapshot hasil Simpan; pemasangan ditahan", async () => {
  const installs = [];
  let release;
  const hold = { settings: new Promise((r) => { release = r; }) };
  const m = await open({ ctx: { os: "macos", ipc: updateIpc(installs, hold) } });
  const a = rawSettings().name;
  edit(m, "name", "B");
  q(m, '[data-action="save"]').click(); // mengirim B
  edit(m, "name", a); // kembali ke A selagi IPC berjalan
  release();
  await tick();
  assert.ok(!q(m, '[data-role="dirty-note"]').hidden, "A masih berbeda dari B yang tersimpan");
  // Snapshot sesudah Simpan memuat B (desktop memperbarui snapshot tersimpannya saat
  // settings_set berhasil, jadi snapshot yang dipancarkan ulang pun memuat B).
  await clickInstall(m);
  assert.deepEqual(installs, [], "pembaruan tidak dipasang selama ada perubahan");
  // Snapshot yang memuat B mengonfirmasi; formulir tetap A sebagai suntingan.
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), name: "B" } });
  assert.ok(!q(m, '[data-role="dirty-note"]').hidden);
  assert.equal(field(m, "name").value, a);
});

test("Simpan tidak membuang suntingan bidang lain yang dibuat selama IPC", async () => {
  let release;
  const hold = { settings: new Promise((r) => { release = r; }) };
  const m = await open({ ctx: { os: "macos", ipc: updateIpc([], hold) } });
  edit(m, "name", "New name");
  q(m, '[data-action="save"]').click();
  // Snapshot menyalakan pengendali; pengguna mematikannya lagi sebelum balasan Simpan.
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), controller: true } });
  edit(m, "controller", false);
  release();
  await tick();
  assert.equal(field(m, "controller").checked, false);
  assert.ok(!q(m, '[data-role="dirty-note"]').hidden);
});

test("suntingan sebelum pengaturan termuat dihitung sebagai perubahan tertunda", async () => {
  const installs = [];
  let loaded;
  const hold = { get: new Promise((r) => { loaded = r; }) };
  const m = await mountPanel("settings", { ctx: { os: "macos", ipc: updateIpc(installs, hold) } });
  await tick();
  edit(m, "name", "Ketikan awal");
  await clickInstall(m);
  assert.deepEqual(installs, [], "pemasangan ditahan");
  loaded(rawSettings());
  await tick();
  assert.equal(field(m, "name").value, "Ketikan awal");
  assert.ok(!q(m, '[data-role="dirty-note"]').hidden);
});

test("snapshot berevisi lama sesudah Simpan tidak melepas nilai hasil Simpan; revisi lebih baru diikuti", async () => {
  const installs = [];
  let release;
  const hold = { settings: new Promise((r) => { release = r; }) };
  const m = await open({ ctx: { os: "macos", ipc: updateIpc(installs, hold) } });
  const a = rawSettings().name;
  const snap = (name, rev) => ({ ...m.raw.state, settings: { ...rawSettings(), name }, settings_rev: rev });
  m.panel.update(snap(a, 5));
  edit(m, "name", "B");
  q(m, '[data-action="save"]').click(); // dikirim pada revisi 5
  edit(m, "name", a); // kembali ke A selagi IPC berjalan
  release();
  await tick();
  // Snapshot A yang mengantre sebelum engine menerapkan Simpan (revisi 5) tiba sesudah balasan.
  m.panel.update(snap(a, 5));
  assert.ok(!q(m, '[data-role="dirty-note"]').hidden, "A masih berbeda dari B yang tersimpan");
  await clickInstall(m);
  assert.deepEqual(installs, [], "pembaruan ditahan");
  // Snapshot berevisi 6 memuat B (hasil Simpan): A tetap perubahan.
  m.panel.update(snap("B", 6));
  assert.ok(!q(m, '[data-role="dirty-note"]').hidden);
  assert.equal(field(m, "name").value, a);
  // Perubahan luar yang lebih baru (revisi 7) diikuti setelah suntingan dikembalikan.
  edit(m, "name", "B");
  m.panel.update(snap("Dari luar", 7));
  assert.equal(field(m, "name").value, "Dari luar");
  assert.ok(q(m, '[data-role="dirty-note"]').hidden);
});

test("snapshot pra-Simpan dengan revisi lebih tinggi dari yang terlihat tidak melepas hasil Simpan", async () => {
  const installs = [];
  let release;
  const hold = { settings: new Promise((r) => { release = r; }) };
  const m = await open({ ctx: { os: "macos", ipc: updateIpc(installs, hold) } });
  const a = rawSettings().name;
  const snap = (name, rev) => ({ ...m.raw.state, settings: { ...rawSettings(), name }, settings_rev: rev });
  m.panel.update(snap(a, 5));
  edit(m, "name", "B");
  q(m, '[data-action="save"]').click(); // panel melihat revisi 5; engine sudah di revisi 6 (tray)
  edit(m, "name", a);
  release({ settings_rev: 7 }); // engine menerapkan Simpan pada revisi 7
  await tick();
  m.panel.update(snap(a, 6)); // snapshot revisi 6 (sebelum Simpan) tiba sesudah balasan
  assert.ok(!q(m, '[data-role="dirty-note"]').hidden, "A masih berbeda dari B yang tersimpan");
  await clickInstall(m);
  assert.deepEqual(installs, [], "pembaruan ditahan");
  m.panel.update(snap("B", 7));
  assert.ok(!q(m, '[data-role="dirty-note"]').hidden);
  assert.equal(field(m, "name").value, a);
});

test("balasan Simpan yang terlambat tidak menimpa snapshot yang lebih baru", async () => {
  let release;
  const hold = { settings: new Promise((resolve) => { release = resolve; }) };
  const m = await open({ ctx: { os: "macos", ipc: updateIpc([], hold) } });
  m.panel.update({ ...m.raw.state, settings: rawSettings(), settings_rev: 5 });
  edit(m, "controller", false);
  edit(m, "name", "Nama disimpan");
  q(m, '[data-action="save"]').click();
  edit(m, "name", "Suntingan berikutnya");
  m.panel.update({
    ...m.raw.state,
    settings: { ...rawSettings(), controller: true, name: "Nama disimpan" },
    settings_rev: 7,
  });
  release({ settings_rev: 6 });
  await tick();
  assert.equal(field(m, "controller").checked, true);
  assert.equal(field(m, "name").value, "Suntingan berikutnya");
  assert.equal(q(m, '[data-role="dirty-note"]').hidden, false);
});

test("spasi yang sedang diketik di nama tidak dihapus oleh snapshot lain", async () => {
  const m = await open();
  const base = rawSettings().name;
  edit(m, "name", `${base} `);
  m.panel.update({ ...m.raw.state, settings: rawSettings() }); // snapshot lain (mis. progres transfer)
  assert.equal(field(m, "name").value, `${base} `);
  edit(m, "name", `${base} Utama`);
  q(m, '[data-action="save"]').click();
  await tick();
  assert.equal(setCalls(m).at(-1).args.patch.name.after, `${base} Utama`);
});

// ---- audit UI/UX 3 ----
test("validasi gagal: kolom salah ber-aria-invalid, fokus ke kolom salah pertama, bersih lagi saat lolos", async () => {
  const m = await open();
  const focused = [];
  for (const f of ["name", "port", "chord_key"]) field(m, f).focus = () => focused.push(f);
  const save = () => { q(m, '[data-action="save"]').click(); return tick(); };
  const invalid = () => ["name", "port", "chord_key"].filter((f) => field(m, f).getAttribute("aria-invalid") === "true");
  edit(m, "name", "   ");
  edit(m, "port", "0");
  await save();
  assert.deepEqual(invalid(), ["name", "port"]);
  assert.deepEqual(focused, ["name"]);
  edit(m, "name", "ok");
  await save();
  assert.deepEqual(invalid(), ["port"]);
  assert.deepEqual(focused, ["name", "port"]);
  edit(m, "port", "80");
  for (const k of ["ctrl", "alt", "shift", "meta"]) edit(m, `chord_${k}`, false);
  await save();
  assert.deepEqual(invalid(), ["chord_key"]);
  assert.deepEqual(focused, ["name", "port", "chord_key"]);
  assert.equal(setCalls(m).length, 0);
  edit(m, "chord_ctrl", true);
  await save();
  assert.deepEqual(invalid(), []);
  assert.deepEqual(focused, ["name", "port", "chord_key"], "simpan yang lolos tidak memindahkan fokus");
  assert.equal(setCalls(m).length, 1);
});

test("saved revision, bind failure and retry preserve unsaved edits in both notice/reply orders", async () => {
  for (const noticeFirst of [true, false]) {
    let reply;
    let retried = 0;
    const m = await open({ctx: {os: "macos", ipc: { async invoke(cmd, args) {
      if (cmd === "settings_get") return rawSettings();
      if (cmd === "settings_set") return new Promise(resolve => { reply = resolve; });
      if (cmd === "set_listening") { assert.deepEqual(args, {on: true}); retried++; }
    }}}});
    const old = rawSettings();
    m.panel.update({...m.raw.state, settings: old, settings_rev: 2});
    edit(m, "port", "25101");
    q(m, '[data-action="save"]').click();
    if (noticeFirst) m.panel.listenFailed("Port is busy");
    reply({settings_rev: 3});
    await tick();
    if (!noticeFirst) m.panel.listenFailed("Port is busy");
    m.panel.update({...m.raw.state, settings: {...old, port: 25101}, settings_rev: 3});
    assert.match(q(m, '[data-role="saved"]').textContent, /revision 3/);
    const status = q(m, '[data-role="listener"]');
    const retry = q(m, '[data-action="retry-listener"]');
    assert.match(status.textContent, /24832.*25101.*Port is busy/);
    assert.equal(field(m, "port").closest("details").open, true);
    edit(m, "name", "Local draft");
    retry.click();
    assert.equal(retried, 0);
    edit(m, "name", old.name);
    retry.click();
    await tick();
    assert.equal(retried, 1);
    m.panel.update({...m.raw.state, me: {...m.raw.state.me, port: 25101}, settings: {...old, port: 25101}, settings_rev: 3});
    assert.equal(retry.hidden, true);
    assert.equal(status.textContent, "Listening on port 25101.");
    m.panel.unmount();
  }
});

test("Unavailable backends stay disabled and preserve saved preferences", async () => {
  for (const os of ["macos", "windows", "linux"]) {
    const m = await open({ ctx: { os } });
    const support = [waylandCell(os === "linux" ? "not-in-build" : "passed"),
      { os, feature: "capture", route: "ble", status: "not-in-build" }];
    m.panel.update({ ...m.raw.state, support });
    assert.ok(field(m, "exp_wayland").hasAttribute("disabled"));
    assert.ok(field(m, "exp_ble").hasAttribute("disabled"));
    edit(m, "name", "Test desktop");
    q(m, '[data-action="save"]').click();
    await tick();
    assert.deepEqual(Object.keys(setCalls(m)[0].args.patch), ["name"]);
  }
});

test("a busy shared pointer explains how to stop sharing before any download", async () => {
  const reason = "Another device is following this pointer. Turn off shared pointer in Settings.";
  const m = await open({ ctx: { os: "macos", ipc: { async invoke(cmd) {
    if (cmd === "settings_get") return rawSettings();
    if (cmd === "app_update_info") return { version: "0.1.4", enabled: true };
    if (cmd === "app_update_check") return "0.1.5";
    if (cmd === "app_update_install") throw { code: "sesi_aktif", message: reason };
  } } } });
  const button = q(m, '[data-action="app-update"]');
  const status = q(m, '[data-role="app-update-status"]');
  button.click();
  assert.match(status.textContent, /Checking whether Tetituts can restart/);
  assert.ok(q(m, "progress").parent.hidden);
  await tick();
  assert.equal(status.textContent, reason);
  assert.equal(button.textContent, "Install version 0.1.5");
  m.panel.unmount();
});

for (const action of ["app-update", "restart-backends"]) {
  test(`${action} locks settings and competing restart commands until failure, including across snapshots`, async t => {
    const commands = [];
    let fail;
    const m = await open({ ctx: { os: "windows", ipc: { async invoke(cmd) {
      if (cmd === "settings_get") return rawSettings();
      if (cmd === "app_update_info") return { version: "1", enabled: true };
      if (cmd === "app_update_check") return "2";
      commands.push(cmd);
      return new Promise((_, reject) => { fail = reject; });
    } } } });
    t.after(() => m.panel.unmount());
    const s = structuredClone(m.raw.state);
    s.backends = { session: "windows", ble: false, wayland: false, named_profile: false };
    s.support = [{ os: "windows", route: "ble", status: "passed" }];
    s.settings.experimental.ble = true;
    s.me.listening = false;
    s.settings.listening = true;
    m.panel.update(s);
    const update = q(m, '[data-action="app-update"]');
    const restart = q(m, '[data-action="restart-backends"]');
    const retry = q(m, '[data-action="retry-listener"]');
    const folder = q(m, '[data-action="pick-dir"]');
    const enabled = () => {
      for (const button of [update, restart, retry, folder]) {
        assert.ok(!button.hidden && !button.disabled && !button.hasAttribute("disabled"));
      }
      assert.ok(!field(m, "name").hasAttribute("disabled"));
      assert.ok(!field(m, "autostart").disabled);
    };
    enabled();
    q(m, `[data-action="${action}"]`).click();
    assert.ok(restart.disabled);
    assert.ok(retry.disabled);
    m.panel.update(structuredClone(s));
    assert.ok(field(m, "name").hasAttribute("disabled"));
    assert.ok(field(m, "autostart").disabled);
    for (const button of [update, restart, retry, folder]) button.click();
    assert.deepEqual(commands, [action === "app-update" ? "app_update_install" : "app_relaunch"]);
    fail(Error("device in use"));
    await tick();
    enabled();
    assert.ok(field(m, "exp_wayland").hasAttribute("disabled"));
    assert.match(action === "app-update" ? q(m, '[data-role="app-update-status"]').textContent : err(m, "form"), /device in use/);
  });
}

test("return key options and login ownership follow the active desktop session", async () => {
  const m = await open();
  const state = structuredClone(m.raw.state);
  const keys = () => field(m, "chord_key").children.map(o => o.getAttribute("value"));
  state.backends = { session: "macos", unsupported_return_keys: ["Pause", "F24", "CapsLock"], named_profile: true };
  m.panel.update(state);
  for (const key of state.backends.unsupported_return_keys) assert.ok(!keys().includes(key), key);
  assert.ok(keys().includes("Escape"));
  assert.equal(field(m, "autostart").disabled, true);
  edit(m, "autostart", true);
  assert.equal(q(m, '[data-action="save"]').getAttribute("aria-disabled"), "true");
  state.backends = { session: "wayland" };
  m.panel.update(state);
  assert.ok(keys().includes("F24"));
  assert.equal(field(m, "autostart").disabled, false);
  m.panel.unmount();
});
