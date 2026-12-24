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
    ["receive_dir", "Incoming files"], ["exp_ble", "Device integrations"],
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
    const message = byId(field(m, key).getAttribute("aria-errormessage"));
    assert.equal(message, q(m, `[data-error="${error}"]`));
    assert.equal(message.getAttribute("aria-live"), "assertive");
    assert.equal(message.getAttribute("aria-atomic"), "true");
    assert.equal(message.hasAttribute("role"), false, "keep the text node readable over AT-SPI");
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
  let focusReturns = 0;
  shortcut.querySelector("summary").focus = () => focusReturns++;
  shortcut.open = true;
  for (const event of [{ isComposing: true }, { keyCode: 229 }, { repeat: true }, { defaultPrevented: true }]) {
    shortcut.dispatch("keydown", { key: "Escape", ...event, stopPropagation() { assert.fail("Intercepted Escape"); } });
    assert.equal(shortcut.open, true);
  }
  assert.equal(focusReturns, 0);
  shortcut.dispatch("keydown", { key: "Escape", stopPropagation() {} });
  assert.equal(shortcut.open, false);
  assert.equal(focusReturns, 1);
  const keys = () => shortcut.querySelectorAll("kbd").map(k => k.textContent);
  assert.deepEqual(keys(), ["Ctrl", "Alt", "Shift", "Esc"]);
  edit(m, "chord_key", "KeyX");
  edit(m, "chord_meta", true);
  assert.deepEqual(keys(), ["Ctrl", "Alt", "Shift", "Win", "X"]);
  assert.equal(shortcut.querySelector("summary").getAttribute("aria-label"), keys().join(" + ") + " Edit return shortcut");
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

test("Wayland distinguishes the focused return shortcut from outgoing capture", async t => {
  const m = await linuxWithWayland();
  t.after(() => m.panel.unmount());
  const load = session => m.panel.update({ ...m.raw.state, backends: { session, wayland: true } });
  const note = () => q(m, '[id="settings-chord-note"]');
  load("wayland");
  assert.ok(!note().hidden);
  assert.match(note().textContent, /receiving input.*Tetituts window.*Take back control/);
  assert.equal(field(m, "chord_key").getAttribute("aria-describedby")?.includes("settings-chord-note"), true);
  load("x11");
  assert.ok(note().hidden);
  assert.doesNotMatch(field(m, "chord_key").getAttribute("aria-describedby") ?? "", /settings-chord-note/);
});

test("only unavailable integrations collapse and a support refresh preserves the disclosure", async () => {
  const m = await linuxWithWayland();
  assert.match(q(m, '[id="settings-startup-note"]').textContent, /Without a tray.*quits/);
  const details = field(m, "exp_drag_native").closest("details");
  const restart = q(m, '[data-role="integration-restart"]');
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

test("manual updates open only the official page on request, without checking or installing", async t => {
  const page = "https://github.com/rutofui/Tetituts/releases/latest";
  let fail;
  const requests = [];
  const m = await open({ ctx: { os: "linux", ipc: { async invoke(cmd, args) {
    if (cmd === "settings_get") return rawSettings();
    if (cmd === "app_update_info") return { version: "1.0.0", enabled: false, reason: "Manual updates only.", download_page: page };
    if (cmd.startsWith("app_")) requests.push([cmd, args]);
    if (cmd === "app_open_downloads" && requests.length === 1) {
      return new Promise((_, reject) => { fail = reject; });
    }
  } } } });
  t.after(() => m.panel.unmount());
  const button = q(m, '[data-action="app-update"]');
  const status = q(m, '[data-role="app-update-status"]');
  assert.deepEqual(requests, []);
  assert.ok(!button.hidden);
  assert.equal(button.textContent, "Open GitHub Releases");
  assert.ok(q(m, '[id="settings-auto-update"]').parent.hidden);
  button.click();
  button.click();
  await tick();
  assert.deepEqual(requests, [["app_open_downloads", undefined]]);
  assert.equal(button.getAttribute("aria-busy"), "true");
  fail(new Error("No default browser"));
  await tick();
  assert.ok(status.textContent.includes(page));
  assert.ok(!button.hasAttribute("aria-busy"));
  button.click();
  await tick();
  assert.deepEqual(requests, Array(2).fill(["app_open_downloads", undefined]));
  assert.match(status.textContent, /browser/i);
  assert.ok(!status.textContent.includes(page));
  assert.equal(button.textContent, "Open GitHub Releases");
});

test("automatic installation on launch only reads and changes the active profile", async () => {
  const data = new Map([["tetituts.autoUpdate.default", "true"]]);
  for (const os of ["linux", "windows"]) {
    const doc = createDocument(["settings"]);
    const keys = [], calls = [];
    doc.defaultView = { localStorage: {
      getItem(key) { keys.push(key); return data.get(key) ?? null; },
      setItem(key, value) { data.set(key, value); },
    } };
    const root = doc.querySelector('[data-panel="settings"]');
    const profile = "office-" + os;
    const panel = mod.mount(root, { os, ipc: { async invoke(cmd) {
      calls.push(cmd);
      if (cmd === "settings_get") return rawSettings();
      if (cmd === "app_update_info") return { profile, version: "1", enabled: true };
      if (cmd === "app_update_check") return "2";
    } } });
    try {
      await tick();
      const toggle = root.querySelector('[id="settings-auto-update"]');
      assert.deepEqual(keys, ["tetituts.autoUpdate." + profile]);
      assert.ok(calls.includes("app_update_check"));
      assert.ok(!calls.includes("app_update_install"));
      assert.equal(toggle.checked, false);
      toggle.checked = true;
      toggle.dispatch("change");
      assert.equal(data.get("tetituts.autoUpdate." + profile), "true");
      toggle.checked = false;
      toggle.dispatch("change");
      assert.equal(data.get("tetituts.autoUpdate.default"), "true");
      assert.equal(data.get("tetituts.autoUpdate." + profile), "false");
    } finally { panel.unmount(); }
  }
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

test("Device names reject hidden direction changes while preserving international text", () => {
  const valid = { port: 24832, chord: { ctrl: true, alt: false, shift: true, meta: false, key: "F7" } };
  for (const name of ["Ruang 👩‍💻", "غرفة ٢", "室".repeat(21)]) {
    assert.equal(validateSettings({ ...valid, name }).ok, true);
  }
  for (const c of ["\u0000", "\n", "\u061c", "\u2028", "\u202e", "\u2066", "\u200b"]) {
    assert.match(validateSettings({ ...valid, name: `Mac${c}B` }).errors.name, /Remove/);
  }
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
  assert.equal(lbl("controller"), "Unverified on physical devices");
  assert.equal(lbl("ble"), "Unverified on physical devices");
  const badge = q(m, '[data-support="ble"]');
  assert.ok(badge.hidden);
  assert.equal(badge.getAttribute("tabindex"), null);
  const checks = q(m, '[data-role="hardware-checks"]');
  assert.ok(!checks.hidden);
  assert.match(checks.querySelector("p").textContent, /Unverified on physical devices.*Bluetooth/);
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
  assert.equal(lbl("controller"), "Unverified on physical devices");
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
  assert.equal(badge.textContent, "Unverified on physical devices");
  assert.ok(badge.hidden);
  assert.equal(badge.getAttribute("tabindex"), null);
  assert.match(q(m, '[data-role="hardware-checks"]').querySelector("p").textContent, /Share one pointer/);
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
  assert.match(note.textContent, /Use Mouse & keyboard on Linux/);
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

// Device integrations and restart requirements
test("K-26: sakelar wayland, drag_native, ble ada; keterangan perlu mulai ulang; tersimpan lewat settings_set", async () => {
  const m = await linuxWithWayland();
  for (const k of ["wayland", "drag_native", "ble"]) assert.ok(field(m, `exp_${k}`), k);
  assert.match(q(m, '[data-role="integration-restart"]').textContent, /restart the app/);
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
  assert.equal(q(m, '[data-support="ble"]').textContent, "Unverified on physical devices");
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
  assert.ok(restart.hidden);
  const link = q(m, '[data-action="open-bluetooth"]');
  assert.ok(!link.hidden);
  assert.match(q(m, '[data-role="ble-hint"]').textContent, /Find devices/);
  s.backends.session = "wayland";
  s.settings.experimental.wayland = true;
  m.panel.update(s);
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
  assert.ok(!restart.hidden, "the controller can retry a denied InputCapture request");
  assert.match(q(m, '[data-role="wayland-hint"]').textContent, /InputCapture/);
  assert.ok(!field(m, "exp_wayland").hasAttribute("disabled"));
  assert.match(q(m, '[data-role="wayland-hint"]').textContent, /capture unavailable, remote input ready, text clipboard available/);
  assert.match(q(m, '[data-role="ble-hint"]').textContent, /searching from this computer/);
  s.backends.caps = ["control_source"];
  m.panel.update(s);
  assert.ok(!restart.hidden && !restart.disabled);
  assert.match(q(m, '[data-role="integration-restart"]').textContent, /request access again/);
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
  assert.equal(label("controller"), "Unverified on physical devices");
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

test("a late Enter from the input method cannot save or delay the next edit", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  const name = field(m, "name");
  name.dispatch("compositionstart", { timeStamp: 10 });
  edit(m, "name", "서울");
  name.dispatch("keydown", { key: "Enter", timeStamp: 22 });
  name.dispatch("compositionend", { timeStamp: 40, data: "울" });
  name.dispatch("keydown", { key: "Enter", timeStamp: 39 });
  name.dispatch("keydown", { key: "Enter", timeStamp: 40 });
  await tick();
  assert.equal(setCalls(m).length, 0);
  // A new key can arrive immediately, even when the WebView lost keyup.
  name.dispatch("keydown", { key: "Enter", timeStamp: 41 });
  await tick();
  assert.deepEqual(setCalls(m).map(c => c.args.patch.name.after), ["서울"]);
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
    for (const event of [{ isComposing: true }, { keyCode: 229 }, { repeat: true }, { defaultPrevented: true }]) {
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
      if (cmd === "retry_listening") { assert.deepEqual(args, { target: { port: 25101 } }); retried++; }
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
    s.backends = { session: "wayland", ble: false, wayland: false, named_profile: false };
    s.support = [waylandCell("passed")];
    s.settings.experimental.wayland = true;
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
    assert.ok(field(m, "exp_ble").hasAttribute("disabled"));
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

test("a sign-in retry preserves drafts, blocks duplicate clicks and reports an OS refusal inline", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  let complete;
  m.ipc.useFake({ state: m.raw.state, handlers: {
    ...m.fake.handlers, retry_autostart: () => new Promise((resolve, reject) => { complete = { resolve, reject }; }),
  } });
  const retry = q(m, '[data-action="retry-autostart"]');
  const attempts = () => m.ipc.calls().filter(c => c.cmd === "retry_autostart").length;
  assert.ok(retry.hidden);
  m.panel.loginIssue("Check sign-in permissions.");
  const described = q(m, '[id="settings-login-status"]');
  assert.equal(retry.getAttribute("aria-describedby"), described.getAttribute("id"));
  assert.equal(described.getAttribute("aria-live"), "polite");
  assert.equal(described.textContent, "Check sign-in permissions.");
  assert.equal(retry.hidden, false);
  edit(m, "name", "Studio computer");
  edit(m, "autostart", true);
  retry.click();
  assert.equal(attempts(), 0);
  assert.ok(retry.disabled);
  edit(m, "autostart", false);
  retry.click();
  retry.click();
  assert.equal(attempts(), 1);
  assert.equal(retry.getAttribute("aria-busy"), "true");
  complete.reject({ message: "Permission denied." });
  await tick();
  assert.equal(q(m, '[id="settings-login-status"]').textContent, "Permission denied.");
  assert.ok(!retry.hidden && !retry.disabled);
  retry.click();
  assert.equal(attempts(), 2);
  complete.resolve();
  await tick();
  assert.ok(retry.hidden);
  assert.ok(!retry.hasAttribute("aria-busy"));
  assert.equal(field(m, "name").value, "Studio computer");
  assert.equal(setCalls(m).length, 0);
});

test("retrying input capture is explicit and preserves unsaved settings", async () => {
  let done;
  const m = await open();
  m.ipc.useFake({ state: m.raw.state, handlers: { ...m.fake.handlers, retry_capture: () => new Promise(r => { done = r; }) } });
  const update = (capture, blocked = false) => m.panel.update({ ...m.raw.state, capture, session_blocked: blocked });
  const retry = q(m, '[data-action="retry-capture"]');
  const attempts = () => m.ipc.calls().filter(c => c.cmd === "retry_capture").length;
  edit(m, "name", "Studio computer");
  update("permission_denied", true);
  retry.click();
  assert.equal(attempts(), 0);
  update("failed");
  assert.equal(retry.hidden, false);
  retry.click(); retry.click();
  assert.equal(attempts(), 1);
  assert.equal(retry.getAttribute("aria-busy"), "true");
  update("starting");
  done();
  await tick();
  retry.click();
  assert.equal(attempts(), 1);
  update("running");
  assert.ok(retry.closest("[hidden]"));
  assert.equal(field(m, "name").value, "Studio computer");
  assert.equal(setCalls(m).length, 0);
  m.panel.unmount();
});

test("the first live desktop session overrides a stale WebView OS in pointer settings", async t => {
  const m = await open({ctx: {os: "windows"}});
  t.after(() => m.panel.unmount());
  const cb = field(m, "shared_pointer");
  assert.equal(cb.disabled, false);
  m.panel.update({ ...m.raw.state, backends: { session: "wayland" } });
  assert.ok(cb.disabled);
  assert.match(q(m, '[data-role="shared-pointer-note"]').textContent, /on Linux/);
  m.panel.update({ ...m.raw.state, backends: { session: "windows" } });
  assert.equal(cb.disabled, false);
});

test("Wayland integration reports live capture before static capabilities and links to recovery", async t => {
  const shown = [];
  const m = await open({ ctx: { os: "linux", show: (...args) => shown.push(args) } });
  t.after(() => m.panel.unmount());
  const state = structuredClone(m.raw.state);
  state.backends = { session: "wayland", wayland: true, caps: ["control_source", "control_target", "clip_text"] };
  state.support = [waylandCell("pending-validation")];
  state.settings.experimental.wayland = true;
  state.settings.controller = true;
  const update = (capture, session_blocked = false) =>
    m.panel.update({ ...state, capture, remote_input: "ready", session_blocked });
  const hint = q(m, '[data-role="wayland-hint"]');
  update("starting");
  assert.match(hint.textContent, /waiting for input capture/i);
  assert.doesNotMatch(hint.textContent, /capture available/i);
  edit(m, "name", "Editing the workstation");
  update("permission_denied");
  const showInput = q(m, '[data-action="open-capture"]');
  assert.match(hint.textContent, /capture needs permission/i);
  assert.ok(!showInput.hidden && !showInput.disabled);
  showInput.click();
  assert.deepEqual(shown, [["settings", { capture: true }]]);
  assert.ok(!m.ipc.calls().some(c => c.cmd === "retry_capture"));
  update("failed");
  assert.match(hint.textContent, /capture stopped.*remote input ready/i);
  update("failed", true);
  assert.match(hint.textContent, /paused.*unlocked desktop/i);
  assert.doesNotMatch(hint.textContent, /input ready|capture available/i);
  showInput.click();
  assert.equal(shown.length, 1);
  update("running");
  assert.ok(showInput.hidden);
  assert.match(hint.textContent, /capture ready.*remote input ready/i);
  assert.equal(field(m, "name").value, "Editing the workstation");
  assert.equal(setCalls(m).length, 0);
});

test("Wayland remote input access can be requested again without restarting or losing a draft", async () => {
  const m = await linuxWithWayland();
  const state = structuredClone(m.raw.state);
  state.backends = { session: "wayland", wayland: true, caps: ["control_source"] };
  state.support = [waylandCell("pending-validation")];
  state.settings.experimental.wayland = true;
  const retry = q(m, '[data-action="retry-remote-input"]');
  const restart = q(m, '[data-action="restart-backends"]');
  const hint = q(m, '[data-role="wayland-hint"]');
  const update = (remote_input, session_blocked = false) => m.panel.update({ ...state, remote_input, session_blocked });
  let reject;
  const attempts = () => m.ipc.calls().filter(c => c.cmd === "retry_remote_input").length;
  m.ipc.useFake({ state, handlers: { ...m.fake.handlers, retry_remote_input: () => new Promise((_, r) => { reject = r; }) } });
  update("permission_denied", true);
  assert.ok(!retry.hidden && retry.disabled && restart.hidden);
  assert.match(hint.textContent, /active, unlocked desktop/);
  retry.click();
  assert.equal(attempts(), 0);
  edit(m, "name", "Studio");
  update("permission_denied");
  assert.match(hint.textContent, /access denied/);
  retry.click(); retry.click();
  assert.equal(attempts(), 1);
  reject(Error("Desktop portal unavailable"));
  await tick();
  assert.match(hint.textContent, /portal unavailable/);
  assert.ok(!retry.disabled);
  m.doc.activeElement = retry;
  field(m, "exp_wayland").focus = () => { m.doc.activeElement = field(m, "exp_wayland"); };
  update("starting");
  assert.ok(retry.hidden && restart.hidden);
  assert.match(hint.textContent, /permission prompt/);
  assert.equal(m.root.ownerDocument.activeElement, field(m, "exp_wayland"));
  for (const phase of ["paused", "ready"]) {
    update(phase);
    assert.ok(retry.hidden);
  }
  update("failed");
  assert.ok(!retry.hidden && restart.hidden);
  assert.match(hint.textContent, /RemoteDesktop portal.*try again/i);
  assert.doesNotMatch(hint.textContent, /denied|approve|prompt/i);
  assert.equal(attempts(), 1);
  update("unsupported");
  assert.ok(retry.hidden && restart.hidden);
  assert.match(hint.textContent, /remote input unavailable/);
  assert.match(hint.textContent, /RemoteDesktop.*EIS.*X11/);
  assert.doesNotMatch(hint.textContent, /approve|prompt/i);
  retry.click();
  assert.equal(attempts(), 1);
  assert.equal(field(m, "name").value, "Studio");
  edit(m, "exp_wayland", false);
  assert.ok(retry.hidden);
  m.panel.unmount();
});

test("slow update information offers retry and a late result cannot trigger installation", async t => {
  const doc = createDocument(["settings"]);
  doc.defaultView = { localStorage: { getItem: () => "true" } };
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const root = doc.querySelector('[data-panel="settings"]');
  const calls = [];
  let release;
  const panel = mod.mount(root, { os: "windows", ipc: { async invoke(cmd) {
    calls.push(cmd);
    if (cmd === "settings_get") return rawSettings();
    if (cmd === "app_update_info") {
      if (release) return { version: "2", enabled: true };
      return new Promise(r => { release = r; });
    }
    if (cmd === "app_update_check") return "3";
  } } });
  t.after(() => panel.unmount());
  const button = root.querySelector('[data-action="app-update"]');
  t.mock.timers.tick(8100);
  await new Promise(resolve => setImmediate(resolve));
  assert.ok(!root.querySelector("[data-app-updates]").hidden);
  assert.match(button.textContent, /retry/i);
  button.click();
  button.click();
  await new Promise(resolve => setImmediate(resolve));
  release({ version: "1", enabled: false });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(root.querySelector('[data-role="app-version"]').textContent, "Version 2");
  assert.match(button.textContent, /Install version 3/);
  assert.equal(calls.filter(c => c === "app_update_info").length, 2);
  assert.equal(calls.filter(c => c === "app_update_check").length, 1);
  assert.ok(!calls.includes("app_update_install"));
});

const settleSettings = () => new Promise(resolve => setImmediate(resolve));

async function delayedSettings(t, initial = 4) {
  const base = rawSettings();
  const writes = [];
  const checks = [];
  const state = {
    get: () => ({ settings: base, settings_rev: initial }),
    refresh: () => new Promise((resolve, reject) => checks.push({ resolve, reject })),
  };
  const m = await open({ ctx: { os: "windows", state, ipc: { invoke(cmd, args) {
    if (cmd === "settings_get") return Promise.resolve(base);
    if (cmd === "settings_set") return new Promise((resolve, reject) => writes.push({ ...args, resolve, reject }));
    return Promise.resolve(null);
  } } } });
  const publish = (values, settings_rev = 5) => m.panel.update({
    ...m.raw.state, settings: { ...base, ...values }, settings_rev,
  });
  publish({}, initial);
  t.mock.timers.enable({ apis: ["setTimeout"] });
  t.after(() => m.panel.unmount());
  const advance = async ms => { t.mock.timers.tick(ms); await settleSettings(); };
  return { m, base, writes, checks, publish, advance, save: q(m, '[data-action="save"]'),
    discard: q(m, '[data-action="discard"]'), retry: () => q(m, '[data-action="check-settings"]') };
}

for (const timing of ["event", "read", "late"]) {
  for (const result of ["reply", "error"]) {
    test("slow settings save uses the confirmed revision and keeps later edits " + timing + " " + result, async t => {
      const { m, writes, checks, advance, publish, save, discard, retry } = await delayedSettings(t);
      edit(m, "name", "First");
      save.click();
      edit(m, "name", "Second");
      if (timing === "event") publish({ name: "First" });
      await advance(5100);
      if (timing !== "event") {
        assert.equal(checks.length, 1);
        if (timing === "read") publish({ name: "First" });
        checks[0].resolve();
        await settleSettings();
        if (timing === "late") {
          assert.ok(!retry().hidden);
          publish({ name: "First" });
        }
      } else assert.equal(checks.length, 0);
      assert.ok(!save.hasAttribute("aria-busy"));
      assert.ok(!discard.disabled && !discard.hidden);
      assert.equal(field(m, "name").value, "Second");
      assert.equal(writes.length, 1);
      assert.match(m.panel.restartBlock(), /save or discard/i);
      assert.match(q(m, '[data-role="saved"]').textContent, /unsaved/i);
      save.click();
      assert.deepEqual(writes[1].patch, { name: { before: "First", after: "Second" } });
      if (result === "error") writes[0].reject(new Error("old result"));
      else writes[0].resolve({ settings_rev: 5, settings: { ...rawSettings(), name: "First" } });
      await settleSettings();
      assert.equal(err(m, "form"), "");
      assert.equal(save.getAttribute("aria-busy"), "true");
      writes[1].resolve({ settings_rev: 6, settings: { ...rawSettings(), name: "Second" } });
      await settleSettings();
      assert.equal(field(m, "name").value, "Second");
      assert.equal(m.panel.restartBlock(), null);
      assert.equal(writes.length, 2);
    });
  }
}

test("slow settings save requires the entire submitted change and a newer revision", async t => {
  const { m, writes, checks, advance, publish, save, discard, retry } = await delayedSettings(t);
  edit(m, "name", "First");
  edit(m, "port", "054321");
  save.click();
  publish({ name: "First", port: 54321 }, 4);
  await advance(5100);
  assert.equal(checks.length, 1);
  publish({ name: "First" }, 5);
  checks[0].resolve();
  await settleSettings();
  assert.ok(!retry().hidden && discard.disabled);
  assert.match(retry().textContent, /check saved settings/i);
  assert.match(m.panel.restartBlock(), /finish saving/i);
  m.doc.activeElement = retry();
  save.focus = () => { m.doc.activeElement = save; };
  retry().click();
  retry().click();
  save.click();
  assert.equal(checks.length, 2);
  assert.equal(writes.length, 1);
  publish({ name: "First", port: 54321, clipboard_paused: true }, 6);
  checks[1].reject(new Error("superseded read"));
  await settleSettings();
  assert.ok(retry().hidden && !save.hasAttribute("aria-busy"));
  assert.equal(m.doc.activeElement, save);
  assert.equal(m.panel.restartBlock(), null);
  assert.equal(field(m, "port").value, "54321");
  assert.equal(err(m, "form"), "");
  assert.equal(writes.length, 1);
});

test("slow settings save stays recoverable after a failed refresh and preserves an undo", async t => {
  const { m, base, writes, checks, advance, publish, save, discard, retry } = await delayedSettings(t);
  edit(m, "name", "First");
  save.click();
  edit(m, "name", base.name);
  await advance(5100);
  assert.equal(checks.length, 1);
  checks[0].reject(new Error("private detail"));
  await settleSettings();
  assert.match(q(m, '[data-role="settings-check-status"]').textContent, /could not confirm/i);
  assert.doesNotMatch(m.root.textContent, /private detail/);
  assert.equal(save.getAttribute("aria-busy"), "true");
  assert.ok(!retry().hidden);
  assert.equal(writes.length, 1);
  retry().click();
  publish({ name: "First" });
  checks[1].resolve();
  await settleSettings();
  assert.equal(field(m, "name").value, base.name);
  assert.ok(!discard.disabled && !discard.hidden);
  save.click();
  assert.deepEqual(writes[1].patch, { name: { before: "First", after: base.name } });
  assert.equal(checks.length, 2);
});

test("slow settings save drops the pending status on unmount without checking or writing again", async t => {
  const { m, writes, checks, advance, publish, save } = await delayedSettings(t);
  edit(m, "name", "First");
  save.click();
  m.panel.unmount();
  await advance(6000);
  publish({ name: "First" });
  writes[0].reject(new Error("old result"));
  await settleSettings();
  assert.equal(checks.length, 0);
  assert.equal(writes.length, 1);
  assert.equal(m.root.children.length, 0);
});

test("a confirmed save remains complete if a newer external revision wins before the reply", async t => {
  const { m, writes, checks, advance, publish, save } = await delayedSettings(t);
  edit(m, "name", "First");
  save.click();
  publish({ name: "First" }, 5);
  publish({ name: "Later" }, 6);
  await advance(5100);
  assert.equal(m.panel.restartBlock(), null);
  assert.equal(field(m, "name").value, "Later");
  assert.ok(!save.hasAttribute("aria-busy"));
  assert.equal(checks.length, 0);
  writes[0].resolve({ settings_rev: 5, settings: { ...rawSettings(), name: "First" } });
  await settleSettings();
  assert.equal(field(m, "name").value, "Later");
  assert.equal(writes.length, 1);
});

for (const first of ["timeout", "failure", "missing"]) {
  test("loading settings can be retried without losing an early edit after " + first, async t => {
    const calls = [], initial = rawSettings();
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const m = await mountPanel("settings", { ctx: { os: "macos", state: { get: () => null }, ipc: { invoke(cmd) {
      if (cmd === "settings_get") return new Promise((resolve, reject) => calls.push({ resolve, reject }));
      return Promise.resolve(null);
    } } } });
    t.after(() => m.panel.unmount());
    const retry = () => q(m, '[data-action="check-settings"]');
    const save = q(m, '[data-action="save"]');
    edit(m, "name", "Studio");
    assert.equal(save.getAttribute("aria-disabled"), "true");
    if (first === "timeout") t.mock.timers.tick(8100);
    else if (first === "failure") calls[0].reject(new Error("private detail"));
    else calls[0].resolve(null);
    await settleSettings();
    assert.ok(retry() && !retry().hidden);
    assert.match(retry().textContent, /reload settings/i);
    assert.doesNotMatch(m.root.textContent, /private detail/);
    m.doc.activeElement = retry();
    save.focus = () => { m.doc.activeElement = save; };
    retry().click();
    retry().click();
    assert.equal(calls.length, 2);
    calls[1].resolve({ ...initial, name: "Office", port: 28008 });
    await settleSettings();
    assert.equal(m.doc.activeElement, save);
    assert.equal(field(m, "name").value, "Studio");
    assert.equal(field(m, "port").value, "28008");
    assert.ok(!save.hasAttribute("aria-disabled"));
    assert.ok(retry().hidden);
    if (first === "timeout") {
      calls[0].resolve({ ...initial, port: 25555 });
      await settleSettings();
      assert.equal(field(m, "port").value, "28008");
    }
  });
}

for (const ending of ["checked", "disabled", "changed", "recovered", "unmounted", "conflict"]) {
  test("listener retry checks the reviewed port without enabling incoming connections " + ending, async t => {
    let reads = 0, reject;
    const calls = [];
    const base = rawSettings();
    const m = await open({ ctx: { os: "macos",
      state: { get: () => null, async refresh() { ++reads; } },
      ipc: { async invoke(cmd, args) {
        if (cmd === "settings_get") return base;
        if (cmd !== "retry_listening" && cmd !== "set_listening") return;
        calls.push([cmd, args]);
        return new Promise((_, no) => { reject = no; });
      } },
    } });
    const publish = (port, listening = true, bound = 24832, rev = 12) => m.panel.update({
      ...m.raw.state, settings: { ...base, port, listening }, settings_rev: rev,
      me: { ...m.raw.state.me, port: bound, listening },
    });
    publish(25101);
    const retry = q(m, '[data-action="retry-listener"]');
    const note = q(m, '[data-role="listener"]');
    assert.equal(retry.hidden, false);
    t.mock.timers.enable({ apis: ["setTimeout"] });
    t.after(() => { if (ending !== "unmounted") m.panel.unmount(); });
    retry.click();
    retry.click();
    await settleSettings();
    assert.deepEqual(calls, [["retry_listening", { target: { port: 25101 } }]]);
    assert.equal(retry.getAttribute("aria-disabled"), "true");
    assert.match(note.textContent, /Retrying/);
    if (ending === "checked") {
      t.mock.timers.tick(5100);
      await settleSettings();
      assert.equal(reads, 1);
      assert.doesNotMatch(note.textContent, /Retrying/);
      assert.match(note.textContent, /Could not confirm/);
      assert.notEqual(retry.getAttribute("aria-disabled"), "true");
      retry.click();
      await settleSettings();
      assert.equal(calls.length, 2);
      return;
    }
    if (ending === "recovered") {
      let focused = 0;
      m.doc.activeElement = retry;
      field(m, "listening").focus = () => focused++;
      publish(25101, true, 25101);
      assert.equal(focused, 1);
      assert.ok(retry.hidden);
    } else if (ending === "changed") {
      publish(25102, true, 24832, 13);
      assert.match(note.textContent, /25102/);
      assert.notEqual(retry.getAttribute("aria-disabled"), "true");
    } else if (ending === "disabled") {
      publish(25101, false, 24832, 13);
      assert.ok(retry.hidden);
    } else if (ending === "unmounted") {
      m.panel.unmount();
    }
    reject({ code: "settings_conflict", message: "Previous retry expired." });
    await settleSettings();
    t.mock.timers.tick(10000);
    await settleSettings();
    if (ending === "conflict") {
      assert.equal(reads, 1);
      assert.match(note.textContent, /changed|Settings/);
    } else {
      assert.equal(reads, 0);
      assert.doesNotMatch(note.textContent, /Previous retry expired/);
    }
    assert.equal(calls.length, 1);
  });
}

for (const mode of ["match", "legacy", "partial", "no update", "read failed", "edit again", "old snapshot"]) {
  test("a settings save with no starting revision can be reviewed without replay " + mode, async t => {
    const initial = rawSettings();
    const proposed = { ...initial, name: "Studio", port: 25102 };
    const writes = [];
    let reads = 0;
    const m = await open({ ctx: { os: "windows",
      ipc: { invoke(cmd, args) {
        if (cmd === "settings_get") return Promise.resolve(initial);
        if (cmd === "settings_set") return new Promise((resolve, reject) => writes.push({ ...args, resolve, reject }));
        return Promise.resolve(null);
      } },
      state: { get: () => null, async refresh() {
        reads++;
        if (reads === 1 && mode === "read failed") throw new Error("temporary");
        if (reads === 1 && mode === "no update") return;
        const settings = reads === 1 && mode === "partial" ? { ...initial, name: "Studio" }
          : reads === 1 && mode === "old snapshot" ? initial : proposed;
        const snapshot = { ...m.raw.state, settings: structuredClone(settings),
          settings_rev: mode === "legacy" ? null : 11 + reads };
        m.panel.update(snapshot);
        return snapshot;
      } },
    } });
    t.after(() => m.panel.unmount());
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const save = q(m, '[data-action="save"]');
    const check = q(m, '[data-action="check-settings"]');
    edit(m, "name", "Studio");
    edit(m, "port", "25102");
    save.click();
    assert.equal(writes.length, 1);
    if (mode === "edit again") edit(m, "name", "Still typing");
    if (mode === "no update") {
      m.panel.update({ ...m.raw.state, settings: { ...proposed }, settings_rev: 11 });
      assert.equal(save.getAttribute("aria-busy"), "true");
    }
    t.mock.timers.tick(5100);
    await settleSettings();
    const twice = ["partial", "no update", "read failed", "old snapshot"].includes(mode);
    if (twice) {
      assert.equal(save.getAttribute("aria-busy"), "true");
      assert.equal(check.hidden, false);
      check.click();
      check.click();
      await settleSettings();
    }
    assert.equal(reads, twice ? 2 : 1);
    assert.equal(writes.length, 1);
    assert.notEqual(save.getAttribute("aria-busy"), "true");
    assert.ok(check.hidden);
    assert.match(q(m, '[data-role="saved"]').textContent, /saved settings match/i);
    writes[0].reject(new Error("old failure"));
    await settleSettings();
    assert.equal(q(m, '[data-error="form"]').textContent, "");
    assert.equal(field(m, "name").value, mode === "edit again" ? "Still typing" : "Studio");
    if (mode === "edit again") {
      save.click();
      assert.deepEqual(writes[1].patch, { name: { before: "Studio", after: "Still typing" } });
    }
  });
}

test("the initial settings values and revision come from the same read", async t => {
  const base = rawSettings();
  let args, writes = 0;
  const m = await open({ ctx: { os: "windows", state: { get: () => null }, ipc: { invoke(cmd, data) {
    if (cmd === "settings_get") {
      args = data;
      return Promise.resolve({ settings: { ...base, name: "Studio" }, settings_rev: 12 });
    }
    if (cmd === "settings_set") { writes++; return new Promise(() => {}); }
    return Promise.resolve(null);
  } } } });
  t.after(() => m.panel.unmount());
  assert.deepEqual(args, { with_revision: true });
  assert.equal(field(m, "name").value, "Studio");
  edit(m, "name", "Desk");
  const save = q(m, '[data-action="save"]');
  save.click();
  assert.equal(writes, 1);
  const publish = settings_rev => m.panel.update({ ...m.raw.state, settings_rev, settings: { ...base, name: "Desk" } });
  publish(11);
  publish(12);
  assert.equal(save.getAttribute("aria-busy"), "true");
  publish(13);
  assert.notEqual(save.getAttribute("aria-busy"), "true");
  assert.match(q(m, '[data-role="saved"]').textContent, /revision 13/);
});

for (const state of ["unchanged", "unrelated", "different name", "read error", "read pending"]) {
  for (const late of ["accepted", "rejected"]) {
    test(`leave an unconfirmed settings save with the draft intact ${state} ${late}`, async t => {
      const { m, writes, checks, advance, publish, save, discard, retry, base } = await delayedSettings(t);
      const keep = q(m, '[data-action="keep-settings"]');
      assert.ok(keep?.hidden);
      edit(m, "name", "East");
      save.click();
      edit(m, "name", "West");
      await advance(5100);
      assert.equal(checks.length, 1);
      assert.equal(writes.length, 1);
      if (state !== "read pending") {
        if (state === "read error") checks[0].reject(new Error("offline"));
        else {
          if (state === "unchanged") publish({}, 4);
          if (state === "unrelated") publish({ clipboard_paused: true });
          if (state === "different name") publish({ name: "Other" });
          checks[0].resolve();
        }
        await settleSettings();
        assert.ok(!retry().hidden);
        retry().click();
        await settleSettings();
        assert.equal(checks.length, 2);
      }
      assert.ok(!keep.hidden && !keep.disabled);
      m.doc.activeElement = keep;
      save.focus = () => { m.doc.activeElement = save; };
      keep.click();
      keep.click();
      assert.ok(m.doc.activeElement === save);
      assert.ok(!save.hasAttribute("aria-busy") && !save.hasAttribute("aria-disabled"));
      assert.ok(!discard.hidden && !discard.disabled);
      assert.ok(retry().hidden && keep.hidden);
      assert.equal(field(m, "name").value, "West");
      assert.equal(q(m, '[data-role="saved"]').textContent, "");
      assert.match(q(m, '[data-role="settings-check-status"]').textContent, /earlier save may still/i);
      assert.match(m.panel.restartBlock(), /save or discard/i);
      assert.equal(writes.length, 1);
      if (state === "different name") {
        discard.click();
        assert.equal(field(m, "name").value, "Other");
        assert.equal(m.panel.restartBlock(), null);
        edit(m, "name", "South");
      }
      save.click();
      assert.equal(writes.length, 2);
      const after = state === "different name" ? "South" : "West";
      assert.deepEqual(writes[1].patch, { name: { before: state === "different name" ? "Other" : base.name, after } });
      checks.at(-1).resolve();
      if (late === "accepted") writes[0].resolve({ settings_rev: 6, settings: { ...base, name: "East" } });
      else writes[0].reject(new Error("old result"));
      await settleSettings();
      assert.equal(err(m, "form"), "");
      assert.equal(save.getAttribute("aria-busy"), "true");
      assert.ok(retry().hidden && keep.hidden);
      assert.equal(field(m, "name").value, after);
      writes[1].resolve({ settings_rev: 7, settings: { ...base, name: after } });
      await settleSettings();
      assert.equal(field(m, "name").value, after);
      assert.equal(m.panel.restartBlock(), null);
      assert.equal(writes.length, 2);
      assert.equal(q(m, '[data-role="settings-check-status"]').textContent, "");
    });
  }
}

test("Held Enter does not reopen a dismissed receiving folder picker", async t => {
  let calls = 0;
  const m = await open({ ctx: { os: "windows", ipc: { async invoke(cmd) {
    if (cmd === "settings_get") return rawSettings();
    if (cmd === "pick_receive_dir") { calls++; return null; }
  } } } });
  t.after(() => m.panel.unmount());
  const picker = q(m, '[data-action="pick-dir"]');
  for (const repeat of [false, true, true, false]) {
    let prevented = false;
    picker.dispatch("keydown", { key: "Enter", repeat, preventDefault() { prevented = true; } });
    if (!prevented) picker.click();
    await tick();
  }
  assert.equal(calls, 2);
});

test("Diagnostic buttons keep keyboard focus and reject duplicate requests until each finishes", async t => {
  const pending = [];
  const m = await open({ ctx: { os: "windows", ipc: { invoke(cmd) {
    if (cmd === "settings_get") return rawSettings();
    if (cmd === "app_update_info") return { version: "1", enabled: false };
    return new Promise((resolve, reject) => pending.push({ cmd, resolve, reject }));
  } } } });
  t.after(() => m.panel.unmount());
  const copy = q(m, '[data-action="copy_diagnostics"]');
  const folder = q(m, '[data-action="open_log_folder"]');
  const status = q(m, '[data-role="diagnostics-status"]');
  for (const b of [copy, folder]) {
    b.click();
    b.click();
    assert.ok(!b.disabled && !b.hasAttribute("disabled"));
    assert.equal(b.getAttribute("aria-busy"), "true");
    assert.equal(b.getAttribute("aria-disabled"), "true");
  }
  assert.deepEqual(pending.map(p => p.cmd), ["copy_diagnostics", "open_log_folder"]);
  pending[1].reject(new Error("private folder path"));
  await tick();
  assert.match(status.textContent, /Could not open/);
  assert.doesNotMatch(status.textContent, /private/);
  pending[0].resolve();
  await tick();
  assert.match(status.textContent, /Could not open/);
  for (const b of [copy, folder]) assert.ok(!b.hasAttribute("aria-busy") && !b.hasAttribute("aria-disabled"));
  copy.click();
  assert.equal(pending.length, 3);
  pending[2].resolve();
  await tick();
  assert.match(status.textContent, /copied to the clipboard/);
});

test("Diagnostic results from a closed panel cannot change its status or start another copy", async () => {
  let finish, copies = 0;
  const m = await open({ ctx: { os: "windows", ipc: { invoke(cmd) {
    if (cmd === "settings_get") return rawSettings();
    if (cmd === "copy_diagnostics") {
      copies++;
      return new Promise(resolve => { finish = resolve; });
    }
  } } } });
  const copy = q(m, '[data-action="copy_diagnostics"]');
  const status = q(m, '[data-role="diagnostics-status"]');
  copy.click();
  const before = status.textContent;
  m.panel.unmount();
  finish();
  await tick();
  copy.click();
  assert.equal(status.textContent, before);
  assert.equal(copies, 1);
});
