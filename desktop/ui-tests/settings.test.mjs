import test from "node:test";
import assert from "node:assert/strict";
import { createDocument, Element, mountPanel, readRawFixtures, UI_DIR } from "./harness.mjs";
import { pathToFileURL } from "node:url";
import path from "node:path";
import fs from "node:fs";

const mod = await import(pathToFileURL(path.join(UI_DIR, "panels", "settings.js")).href);
const { validateSettings } = mod;
const { chordProblem } = await import(pathToFileURL(path.join(UI_DIR, "lib", "keyboard.js")).href);
const tick = () => new Promise((r) => setTimeout(r, 0));

async function open(opts = {}) {
  const m = await mountPanel("settings", { ctx: { os: "macos" }, ...opts });
  await tick();
  return m;
}
const q = (m, sel) => m.root.querySelector(sel);
const field = (m, f) => q(m, `[data-field="${f}"]`);
const err = (m, k) => q(m, `[data-error="${k}"]`).textContent;
const save = (m, key) => q(m, `[data-action="save-${key}"]`);
const cancel = (m, key) => q(m, `[data-action="cancel-${key}"]`);
const editor = (m, key) => save(m, key).parent;
const setCalls = (m) => m.ipc.calls().filter((c) => c.cmd === "settings_set");
// Edit like a user: change the value, then fire input and change.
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

test("the theme follows the system until another one is chosen, and applies at once", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  m.panel.update(m.raw.state);
  const theme = field(m, "theme");
  assert.equal(theme.tagName, "SELECT");
  assert.deepEqual(theme.children.map(o => [o.getAttribute("value"), o.textContent]), [["system", "System"], ["light", "Light"], ["dark", "Dark"]]);
  assert.equal(q(m, '[for="settings-theme"]').textContent, "Theme");
  assert.equal(theme.value, "system", "the setting is left out of the JSON while it is the default");
  edit(m, "theme", "dark");
  assert.deepEqual(setCalls(m).map(c => c.args), [{ patch: { theme: { before: "system", after: "dark" } } }], "one write, without a Save button");
  await tick();
  m.panel.update({ ...m.raw.state, settings: { ...m.raw.state.settings, theme: "light" }, settings_rev: (m.raw.state.settings_rev ?? 0) + 10 });
  await tick();
  assert.equal(theme.value, "light", "a change made elsewhere is shown");
});

test("diagnostics defaults on and an explicit opt-out applies at once", async () => {
  const m = await open();
  assert.equal(field(m, "diagnostics").checked, true);
  edit(m, "diagnostics", false);
  await tick();
  assert.deepEqual(setCalls(m).map(c => c.args.patch), [{ diagnostics: { before: true, after: false } }]);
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
    ["name", "This computer"], ["controller", "Using several computers"],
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
    const message = byId(field(m, key).getAttribute("aria-errormessage"));
    assert.equal(message, q(m, `[data-error="${error}"]`));
    assert.equal(message.getAttribute("aria-live"), "assertive");
    assert.equal(message.getAttribute("aria-atomic"), "true");
    assert.equal(message.hasAttribute("role"), false, "keep the text node readable over AT-SPI");
  }
});

test("each Settings page holds its own controls, and only one page is shown", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  m.panel.update(m.raw.state);
  const shown = () => m.root.querySelectorAll("[data-page]").filter(p => !p.hidden).map(p => p.getAttribute("data-page"));
  const pageOf = key => field(m, key).closest("[data-page]").getAttribute("data-page");
  for (const [key, page] of [
    ["name", "general"], ["autostart", "general"], ["receive_dir", "general"], ["auto_accept_files", "general"],
    ["controller", "input"], ["shared_pointer", "input"], ["chord_key", "input"],
    ["listening", "network"], ["port", "network"],
    ["exp_ble", "advanced"], ["exp_drag_native", "advanced"], ["diagnostics", "advanced"],
  ]) assert.equal(pageOf(key), page, key);
  assert.equal(q(m, '[data-role="hardware-checks"]').closest("[data-page]").getAttribute("data-page"), "advanced");
  assert.equal(field(m, "port").closest("details"), null, "the port is not hidden behind a fold");
  assert.deepEqual(shown(), ["general"]);
  // Shortcuts from other panels name their subject. The panel knows the page.
  for (const [opts, page, target] of [
    [{ network: true }, "network", "port"], [{ listening: true }, "network", "listening"],
    [{ sharedPointer: true }, "input", "shared_pointer"],
    [{ control: true }, "input", "controller"], [{ login: true }, "general", "autostart"],
  ]) {
    assert.ok(m.panel.open(opts) === field(m, target), target);
    assert.deepEqual(shown(), [page]);
    assert.equal(m.panel.page, page);
  }
  assert.ok(m.panel.open({ shortcut: true }) === q(m, '[data-action="record-shortcut"]'));
  assert.deepEqual(shown(), ["input"]);
  assert.ok(m.panel.open({ destination: true }) === q(m, '[data-action="pick-dir"]'));
  assert.equal(m.panel.open({ page: "advanced" }), null);
  assert.deepEqual(shown(), ["advanced"]);
  m.panel.open();
  assert.deepEqual(shown(), ["general"], "Settings always opens on General");
});

test("an invalid port is rejected before anything is sent", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  m.panel.update(m.raw.state);
  edit(m, "port", "65536");
  save(m, "port").click();
  assert.equal(field(m, "port").getAttribute("aria-invalid"), "true");
  assert.equal(setCalls(m).length, 0);
});

test("pointer help is expandable and shortcut keycaps follow edits, validation and cancel", async () => {
  const m = await open({ ctx: { os: "windows" } });
  const help = q(m, '[data-role="shared-pointer-note"]').closest("details");
  assert.equal(help.querySelector("summary").textContent, "Learn more");
  assert.match(help.querySelector("summary").getAttribute("aria-label"), /the shared pointer/);
  assert.ok(field(m, "shared_pointer").classList.contains("ui-switch"));
  assert.ok(!field(m, "chord_ctrl").classList.contains("ui-switch"));
  const shortcut = field(m, "chord_key").closest("details");
  const summary = shortcut.querySelector("summary");
  let focusReturns = 0;
  summary.focus = () => { focusReturns++; m.doc.activeElement = summary; };
  shortcut.open = true;
  m.doc.activeElement = field(m, "chord_key");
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
  assert.equal(summary.getAttribute("aria-label"), keys().join(" + ") + " Edit return shortcut");
  for (const mod of ["ctrl", "alt", "meta"]) edit(m, "chord_" + mod, false);
  shortcut.open = false;
  save(m, "chord").click();
  assert.equal(shortcut.open, true, "the invalid shortcut is visible before focus moves");
  assert.equal(field(m, "chord_key").getAttribute("aria-invalid"), "true");
  cancel(m, "chord").click();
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
  assert.match(restart.textContent, /Wayland changes need a restart/);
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

test("Cancel restores the newest saved value of one row and leaves the other rows alone", async () => {
  const toasts = [];
  const m = await open({ ctx: { os: "macos", toast: text => { toasts.push(text); return () => {}; } } });
  assert.ok(editor(m, "name").hidden && editor(m, "port").hidden && editor(m, "chord").hidden);
  edit(m, "name", "Draft");
  edit(m, "port", "0");
  save(m, "port").click();
  assert.match(err(m, "port"), /1 to 65535/);
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), name: "New", port: 30112 } });
  assert.equal(field(m, "name").value, "Draft");
  const port = field(m, "port");
  port.focus = () => { m.doc.activeElement = port; };
  m.doc.activeElement = cancel(m, "port");
  cancel(m, "port").click();
  assert.ok(m.doc.activeElement === port);
  assert.equal(port.value, "30112");
  assert.equal(err(m, "port"), "");
  assert.ok(editor(m, "port").hidden && q(m, '[data-role="port-note"]').hidden);
  assert.equal(field(m, "name").value, "Draft");
  assert.ok(!editor(m, "name").hidden);
  assert.equal(setCalls(m).length, 0);
  cancel(m, "name").click();
  assert.equal(field(m, "name").value, "New");
  assert.deepEqual(toasts, []);
  edit(m, "name", "Final");
  save(m, "name").click();
  await tick();
  assert.deepEqual(toasts, ["Computer name saved."]);
  assert.deepEqual(setCalls(m).map(c => c.args.patch), [{ name: { before: "New", after: "Final" } }]);
});

test("Cancel cannot race a pending save and restores its confirmed result before the snapshot", async () => {
  const m = await open();
  const release = holdSave(m);
  edit(m, "name", "Committed");
  save(m, "name").click();
  save(m, "name").click();
  assert.equal(save(m, "name").getAttribute("aria-busy"), "true");
  assert.equal(cancel(m, "name").getAttribute("aria-disabled"), "true");
  edit(m, "name", "Next");
  cancel(m, "name").click();
  assert.equal(field(m, "name").value, "Next");
  release();
  await tick();
  assert.equal(m.sent.length, 1);
  assert.ok(!save(m, "name").hasAttribute("aria-busy") && !cancel(m, "name").hasAttribute("aria-disabled"));
  cancel(m, "name").click();
  assert.equal(field(m, "name").value, "Committed");
  assert.ok(editor(m, "name").hidden);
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

test("every change is written on its own, with the value it replaces", async () => {
  const m = await linuxWithWayland();
  edit(m, "name", "  Laptop Baru ");
  edit(m, "port", "30000");
  edit(m, "chord_meta", true);
  edit(m, "chord_key", "KeyQ");
  await tick();
  assert.equal(setCalls(m).length, 0, "typed values wait for their own Save");
  edit(m, "auto_accept_files", true);
  edit(m, "exp_wayland", true);
  for (let i = 0; i < 3; i++) await tick();
  save(m, "chord").click();
  save(m, "name").click();
  save(m, "port").click();
  for (let i = 0; i < 4; i++) await tick();
  assert.deepEqual(setCalls(m).map(c => c.args), [
    { patch: { auto_accept_files: { before: false, after: true } } },
    { patch: { exp_wayland: { before: false, after: true } } },
    { patch: { chord: { before: rawSettings().chord, after: { ctrl: true, alt: true, shift: true, meta: true, key: "KeyQ" } } } },
    { patch: { name: { before: rawSettings().name, after: "Laptop Baru" } } },
    { patch: { port: { before: rawSettings().port, after: 30000 } } },
  ]);
});

test("writes wait for each other and quick changes end on the last choice", async () => {
  const m = await open();
  const writes = [];
  m.ipc.useFake({ state: m.raw.state, handlers: { ...m.fake.handlers,
    settings_set: ({ patch }) => new Promise((resolve, reject) => writes.push({ patch, resolve, reject })) } });
  const saved = { ...rawSettings(), autostart: false, diagnostics: true };
  let rev = 5;
  const answer = async change => {
    Object.assign(saved, change);
    writes.at(-1).resolve({ settings_rev: ++rev, settings: { ...saved } });
    await tick();
  };
  m.panel.update({ ...m.raw.state, settings: { ...saved }, settings_rev: rev });
  edit(m, "autostart", true);
  edit(m, "diagnostics", false);
  edit(m, "autostart", false);
  edit(m, "autostart", true);
  edit(m, "autostart", false);
  assert.equal(writes.length, 1, "one write at a time");
  assert.deepEqual(writes[0].patch, { autostart: { before: false, after: true } });
  await answer({ autostart: true });
  assert.deepEqual(writes[1].patch, { autostart: { before: true, after: false } });
  await answer({ autostart: false });
  assert.deepEqual(writes[2].patch, { diagnostics: { before: true, after: false } });
  edit(m, "diagnostics", true);
  edit(m, "diagnostics", false);
  await answer({ diagnostics: false });
  assert.equal(writes.length, 3, "back to the value that was just saved: nothing to send");
  assert.equal(field(m, "autostart").checked, false);
  assert.equal(field(m, "diagnostics").checked, false);
  assert.equal(m.panel.restartBlock(), null);
});

test("a failed change returns the switch to the saved value and says why", async () => {
  const m = await open();
  let failure = { code: "x", message: "The disk is full." };
  m.ipc.useFake({ state: m.raw.state, handlers: { ...m.fake.handlers, settings_set: () => { throw failure; } } });
  edit(m, "autostart", true);
  edit(m, "auto_accept_files", true);
  for (let i = 0; i < 2; i++) await tick();
  assert.equal(field(m, "autostart").checked, false);
  assert.match(err(m, "autostart"), /Couldn’t save this change\. The disk is full\./);
  assert.equal(field(m, "auto_accept_files").checked, false);
  assert.match(err(m, "auto_accept_files"), /The disk is full/);
  assert.equal(err(m, "listening"), "");
  failure = { code: "settings_conflict", message: "internal" };
  edit(m, "autostart", true);
  assert.equal(err(m, "autostart"), "", "a new attempt clears the old message");
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), controller: false } });
  await tick();
  assert.equal(field(m, "autostart").checked, false);
  assert.match(err(m, "autostart"), /changed elsewhere/);
  assert.equal(field(m, "controller").checked, false);
  assert.deepEqual(m.notes, []);
});

test("validasi: nama kosong, port tak sah, chord tak sah, tanpa invoke", async () => {
  const m = await open();
  const attempt = key => { save(m, key).click(); return tick(); };
  edit(m, "name", "   ");
  await attempt("name");
  assert.match(err(m, "name"), /Enter a computer name/);
  edit(m, "name", "x".repeat(64));
  await attempt("name");
  assert.match(err(m, "name"), /63 bytes or less/);
  edit(m, "name", "ok");
  for (const p of ["0", "65536", "abc", "", "80.5"]) {
    edit(m, "port", p);
    await attempt("port");
    assert.match(err(m, "port"), /1 to 65535/, p);
  }
  edit(m, "port", "80");
  for (const k of ["ctrl", "alt", "shift", "meta"]) edit(m, `chord_${k}`, false);
  await attempt("chord");
  assert.match(err(m, "chord"), /Ctrl, Alt\/Option, or Cmd\/Win/);
  // Shift saja akan memakan ketikan huruf besar di perangkat tujuan.
  edit(m, "chord_shift", true);
  await attempt("chord");
  assert.match(err(m, "chord"), /Shift alone/);
  edit(m, "chord_shift", false);
  edit(m, "chord_ctrl", true);
  edit(m, "chord_key", "Foo");
  await attempt("chord");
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

test("validateSettings checks the name, the port and the shortcut", () => {
  const ok = { name: "a", port: 1, chord: { ctrl: true, alt: false, shift: false, meta: false, key: "F24" } };
  assert.equal(validateSettings(ok).ok, true);
  assert.equal(validateSettings({ ...ok, port: 65535 }).ok, true);
  assert.equal(validateSettings({ ...ok, port: "24832" }).ok, true);
  assert.equal(validateSettings({ ...ok, port: 65536 }).errors.port !== undefined, true);
  assert.equal(validateSettings({ ...ok, name: "é".repeat(32) }).errors.name !== undefined, true); // 64 byte
  const c = (key, ctrl = true) => ({ ctrl, alt: false, shift: false, meta: false, key });
  const two = key => ({ ...c(key), alt: true });
  for (const k of ["Escape", "KeyA", "Digit0", "F1", "F12", "F24", "Space", "ArrowUp", "Minus"]) assert.equal(chordProblem(two(k)), "", k);
  for (const k of ["F0", "F25", "F01", "Digit10", "Keya", "KeyAB", "Esc", "", "Foo", "ShiftLeft"]) assert.match(chordProblem(two(k)), /main key/, k);
  assert.match(chordProblem(c("Escape", false)), /Choose Ctrl/);
  assert.match(chordProblem({ ...c("KeyA", false), shift: true }), /Shift alone/);
  assert.equal(chordProblem({ ...c("KeyA", false), shift: true, alt: true }), "");
  assert.match(chordProblem(null), /Choose Ctrl/);
  assert.match(validateSettings({ ...ok, chord: c("KeyA") }).errors.chord, /Many apps/);
});

test("a return shortcut may not take over a common command or a system shortcut", () => {
  const chord = text => {
    const parts = text.split("+");
    return { ctrl: false, alt: false, shift: false, meta: false, ...Object.fromEntries(parts.slice(0, -1).map(m => [m, true])), key: parts.at(-1) };
  };
  for (const text of ["ctrl+KeyC", "meta+KeyV", "alt+Tab", "ctrl+Space", "ctrl+Escape", "alt+ArrowLeft"]) {
    assert.match(chordProblem(chord(text), "windows"), /^Many apps use .+Add another modifier/, text);
  }
  for (const text of ["ctrl+F8", "alt+Pause", "meta+ScrollLock"]) assert.equal(chordProblem(chord(text), "windows"), "", text);
  for (const [os, text] of [
    ["windows", "alt+F4"], ["windows", "ctrl+alt+Delete"], ["windows", "ctrl+shift+Escape"],
    ["linux", "ctrl+alt+F2"], ["linux", "ctrl+alt+Delete"], ["macos", "alt+meta+Escape"], ["macos", "ctrl+meta+KeyQ"], ["macos", "shift+meta+Digit4"],
  ]) assert.match(chordProblem(chord(text), os), /^The system uses/, `${os} ${text}`);
  for (const [os, text] of [["macos", "ctrl+alt+F2"], ["windows", "shift+meta+Digit4"]]) assert.equal(chordProblem(chord(text), os), "", `${os} ${text}`);
  // The built-in shortcut stays valid everywhere.
  for (const os of ["windows", "linux", "macos"]) assert.equal(chordProblem(chord("ctrl+alt+shift+Escape"), os), "", os);
});

test("the return shortcut can be recorded from the keyboard", async t => {
  const m = await open({ ctx: { os: "windows" } });
  t.after(() => m.panel.unmount());
  m.panel.update(m.raw.state);
  const record = q(m, '[data-action="record-shortcut"]'), status = q(m, '[id="settings-record-status"]');
  const shortcut = record.closest("details");
  const keys = () => shortcut.querySelectorAll("kbd").map(k => k.textContent);
  const label = () => shortcut.querySelector("summary").getAttribute("aria-label");
  const before = keys(), labelBefore = label();
  const press = (code, { type = "keydown", ...event } = {}) => {
    let handled = false;
    m.doc.dispatch(type, { code, key: code.replace(/^(Key|Digit)|(Left|Right)$/g, ""), ctrlKey: false, altKey: false, shiftKey: false, metaKey: false,
      ...event, preventDefault() { handled = true; }, stopImmediatePropagation() {} });
    return handled;
  };
  assert.equal(status.getAttribute("aria-live"), "polite");
  assert.equal(press("KeyA", { ctrlKey: true, altKey: true }), false, "keys pass through until recording starts");
  shortcut.open = true;
  record.focus = () => { m.doc.activeElement = record; };
  record.click();
  assert.ok(record.hasAttribute("data-recording") && m.doc.activeElement === record, "WebKit needs an explicit focus");
  assert.match(status.textContent, /Hold Ctrl, Alt or Win.+Esc cancels/);

  // Held modifiers are previewed. The saved shortcut keeps its spoken name.
  assert.ok(press("ControlLeft", { ctrlKey: true }));
  assert.deepEqual(keys(), ["Ctrl", "…"]);
  assert.equal(label(), labelBefore);
  // An unsafe choice says why, and recording goes on.
  for (const [code, event, reason] of [
    ["KeyC", { ctrlKey: true }, /Many apps use Ctrl \+ C/],
    ["KeyA", { shiftKey: true }, /Shift alone/],
    ["KeyA", {}, /Choose Ctrl/],
    ["Delete", { ctrlKey: true, altKey: true }, /The system uses/],
    ["MediaPlayPause", { ctrlKey: true, altKey: true }, /can’t use that key/],
    ["KeyQ", { ctrlKey: true, altKey: true, getModifierState: name => name === "AltGraph" }, /AltGr/],
    ["KeyQ", { ctrlKey: true, altKey: true, isComposing: true }, /input method/],
  ]) {
    assert.ok(press(code, event), code);
    assert.match(status.textContent, reason);
    assert.equal(status.getAttribute("data-state"), "error");
    assert.ok(record.hasAttribute("data-recording"));
  }
  press("", { type: "keyup" });
  assert.deepEqual(keys(), before);

  press("KeyB", { ctrlKey: true, altKey: true, repeat: true });
  assert.ok(record.hasAttribute("data-recording"), "a held key is not a new press");
  press("KeyB", { ctrlKey: true, altKey: true });
  assert.ok(!record.hasAttribute("data-recording"));
  assert.deepEqual(keys(), ["Ctrl", "Alt", "B"]);
  assert.match(status.textContent, /^Ctrl \+ Alt \+ B is ready\. Save to use it\.$/);
  assert.ok(!status.hasAttribute("data-state"));
  assert.equal(setCalls(m).length, 0, "recording alone changes nothing");
  // A snapshot from elsewhere must not mix with the recorded keys.
  m.panel.update(m.raw.state);
  assert.deepEqual(keys(), ["Ctrl", "Alt", "B"]);
  save(m, "chord").click();
  assert.deepEqual(setCalls(m).at(-1).args.patch.chord.after, { ctrl: true, alt: true, shift: false, meta: false, key: "KeyB" });
});

test("recording never traps the keyboard", async t => {
  const m = await open({ ctx: { os: "macos" } });
  t.after(() => m.panel.unmount());
  m.panel.update({ ...m.raw.state, backends: { ...m.raw.state.backends, unsupported_return_keys: ["F13"] } });
  const record = q(m, '[data-action="record-shortcut"]'), status = q(m, '[id="settings-record-status"]');
  const recording = () => record.hasAttribute("data-recording");
  const press = (key, event = {}) => {
    let handled = false;
    m.doc.dispatch("keydown", { key, code: key, ...event, preventDefault() { handled = true; } });
    return handled;
  };
  for (const [key, event] of [["Tab", {}], ["Tab", { shiftKey: true }]]) {
    record.click();
    assert.equal(press(key, event), false, "Tab still moves the focus");
    assert.ok(!recording());
    assert.equal(status.textContent, "");
  }
  record.click();
  assert.match(status.textContent, /Hold Ctrl, Option or Cmd/);
  press("F13", { ctrlKey: true });
  assert.match(status.textContent, /F13 isn’t available/);
  assert.ok(press("Escape"));
  assert.ok(!recording());
  assert.match(status.textContent, /hasn’t changed/);
  record.click();
  record.dispatch("blur");
  assert.ok(!recording(), "leaving the button or the window ends recording");
  record.click();
  record.click();
  assert.ok(!recording(), "the button also stops it");
  assert.ok(editor(m, "chord").hidden);
});

test("a chosen folder applies at once and canceling the picker changes nothing", async () => {
  let reply = { path: "/tmp/terima", label: "Accept" };
  const toasts = [];
  const m = await open({ ctx: { os: "macos", toast: text => { toasts.push(text); return () => {}; } } });
  const release = holdSave(m);
  const { handlers } = m.fake;
  m.ipc.useFake({ state: m.raw.state, handlers: { ...handlers, pick_receive_dir: () => reply,
    settings_set: a => { m.sent.push(a.patch); return m.gate; } } });
  const folder = () => field(m, "receive_dir").textContent;
  q(m, '[data-action="pick-dir"]').click();
  await tick();
  assert.match(folder(), /Accept.*\/tmp\/terima/);
  assert.deepEqual(m.sent, [{ receive_dir: { before: rawSettings().receive_dir, after: "/tmp/terima" } }]);
  release();
  await tick();
  assert.deepEqual(toasts, ["Destination folder saved."]);
  for (reply of [null, undefined]) {
    q(m, '[data-action="pick-dir"]').click();
    await tick();
    assert.match(folder(), /\/tmp\/terima/);
  }
  assert.equal(m.sent.length, 1);
  assert.equal(err(m, "receive_dir"), "");
});

test("a refused port keeps the typed value and shows the reason in its row", async () => {
  const m = await open();
  m.ipc.useFake({
    state: m.raw.state,
    handlers: { ...m.fake.handlers, settings_set: () => { throw { code: "port_dipakai", message: "Port sudah dipakai" }; } },
  });
  edit(m, "port", "24833");
  save(m, "port").click();
  await tick();
  assert.match(err(m, "port"), /Port sudah dipakai/);
  assert.equal(field(m, "port").value, "24833");
  assert.ok(!editor(m, "port").hidden && !save(m, "port").hasAttribute("aria-disabled"));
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
  assert.equal(lbl("controller"), "Not yet verified on real computers");
  assert.equal(lbl("ble"), "Not yet verified on real computers");
  const badge = q(m, '[data-support="ble"]');
  assert.ok(badge.hidden);
  assert.equal(badge.getAttribute("tabindex"), null);
  const checks = q(m, '[data-role="hardware-checks"]');
  assert.ok(!checks.hidden);
  assert.match(checks.querySelector("p").textContent, /Not yet verified on real computers.*Bluetooth/);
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
  assert.equal(lbl("controller"), "Not yet verified on real computers");
  assert.equal(lbl("auto_accept_files"), "No verified build for this operating system");
  assert.equal(lbl("drag_native"), "Unavailable on this operating system");
  assert.equal(lbl("ble"), ""); // satu-satunya sel route ble lulus
  assert.equal(lbl("wayland"), "Only available on Linux");
  assert.ok(q(m, '[data-support="ble"]').hidden);
  assert.ok(!badge.hasAttribute("data-tooltip") && !badge.hasAttribute("tabindex"));
});

test("nothing is written after the panel is unmounted", async () => {
  const m = await open();
  edit(m, "name", "X");
  const button = save(m, "name"), autostart = field(m, "autostart");
  m.panel.unmount();
  button.click();
  autostart.checked = true;
  autostart.dispatch("change");
  await tick();
  assert.equal(setCalls(m).length, 0);
  assert.equal(m.root.children.length, 0);
});

const changed = () => ({ ...rawSettings(), controller: false, clipboard_paused: true, listening: false });

test("W-1: simpan memakai state terbaru, bukan salinan saat mount", async () => {
  const m = await open();
  m.panel.update({ ...m.raw.state, settings: changed() });
  edit(m, "name", "Nama Baru");
  save(m, "name").click();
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
  save(m, "name").click();
  await tick();
  assert.match(err(m, "name"), /changed elsewhere.*save again/);
  assert.equal(field(m, "name").value, "Draft");
  assert.deepEqual(setCalls(m)[0].args.patch.name, { before: rawSettings().name, after: "Draft" });
  save(m, "name").click();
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

test("a matching external change releases an edit so a later one cannot be undone by another save", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  const snapshot = (name, settings_rev) =>
    m.panel.update({ ...m.raw.state, settings_rev, settings: { ...rawSettings(), name } });
  edit(m, "name", "Tray");
  snapshot("Tray", 2);
  assert.ok(editor(m, "name").hidden);
  snapshot("Later", 3);
  assert.equal(field(m, "name").value, "Later");
  assert.ok(editor(m, "name").hidden);
  edit(m, "port", "30112");
  save(m, "port").click();
  await tick();
  assert.deepEqual(setCalls(m).map(c => c.args.patch), [{ port: { before: rawSettings().port, after: 30112 } }]);
});

test("W-1: bidang yang disunting tidak tertimpa, bidang lain mengikuti", async () => {
  const m = await open();
  edit(m, "name", "Suntingan");
  m.panel.update({ ...m.raw.state, settings: { ...changed(), name: "Dari Backend" } });
  assert.equal(field(m, "name").value, "Suntingan");
  assert.equal(field(m, "controller").checked, false);
  save(m, "name").click();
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
  assert.equal(q(m, 'label[for="settings-shared_pointer"]').textContent, "Shared pointer");
  const note = q(m, '[data-role="shared-pointer-note"]');
  const badge = q(m, '[data-support="shared_pointer"]');
  assert.equal(badge.textContent, "Not yet verified on real computers");
  assert.ok(badge.hidden);
  assert.equal(badge.getAttribute("tabindex"), null);
  assert.match(q(m, '[data-role="hardware-checks"]').querySelector("p").textContent, /Shared pointer/);
  assert.equal(cb.getAttribute("aria-describedby"), [badge.getAttribute("id"), note.getAttribute("id")].join(" "));
  assert.match(note.textContent, /^Only one cursor stays visible/);
  assert.match(note.textContent, /connect every computer to every other, with control allowed in both directions\./);
  assert.match(note.textContent, /Broadcast.*several computers/);
  assert.ok(!cb.hasAttribute("disabled"));
  edit(m, "shared_pointer", true);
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
// The first write waits for release(). Later writes are answered at once.
function holdSave(m) {
  let release;
  const gate = m.gate = new Promise((r) => { release = r; });
  m.ipc.useFake({ state: m.raw.state, handlers: { ...m.fake.handlers, settings_set: (a) => { m.sent.push(a.patch); return gate; } } });
  m.sent = [];
  return () => release(null);
}

test("R-1: a snapshot during a write is not replaced by the submitted copy", async () => {
  const m = await open();
  const release = holdSave(m);
  edit(m, "name", "X");
  save(m, "name").click();
  await tick();
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), name: "X", clipboard_paused: true } });
  release();
  await tick();
  edit(m, "autostart", true);
  await tick();
  assert.deepEqual(m.sent, [
    { name: { before: rawSettings().name, after: "X" } },
    { autostart: { before: false, after: true } },
  ]);
});

test("R-2: typing during a write is kept, and a switch changed meanwhile follows by itself", async () => {
  const m = await open();
  const release = holdSave(m);
  edit(m, "name", "X");
  save(m, "name").click();
  await tick();
  edit(m, "name", "Y");
  edit(m, "autostart", true);
  assert.equal(m.sent.length, 1);
  release();
  for (let i = 0; i < 2; i++) await tick();
  assert.equal(field(m, "name").value, "Y");
  assert.equal(field(m, "autostart").checked, true);
  assert.ok(!editor(m, "name").hidden);
  save(m, "name").click();
  await tick();
  assert.deepEqual(m.sent.slice(1), [
    { autostart: { before: false, after: true } },
    { name: { before: "X", after: "Y" } },
  ]);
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
test("K-26: the wayland, drag_native and ble switches exist, mention the restart and apply at once", async () => {
  const m = await linuxWithWayland();
  for (const k of ["wayland", "drag_native", "ble"]) assert.ok(field(m, `exp_${k}`), k);
  assert.match(q(m, '[data-role="integration-restart"]').textContent, /restart/);
  edit(m, "exp_wayland", true);
  edit(m, "exp_ble", false);
  for (let i = 0; i < 2; i++) await tick();
  assert.deepEqual(setCalls(m).map(c => c.args.patch), [
    { exp_wayland: { before: false, after: true } }, { exp_ble: { before: true, after: false } },
  ]);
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
  assert.equal(q(m, '[data-support="ble"]').textContent, "Not yet verified on real computers");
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
  assert.match(state("idle","active"), /Discoverable.*Open Connect a computer/);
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
  assert.match(q(m, '[data-role="ble-hint"]').textContent, /Find computers/);
  s.backends.session = "wayland";
  s.settings.experimental.wayland = true;
  m.panel.update(s);
  assert.equal(restart.hidden, false);
  edit(m, "exp_drag_native", true);
  assert.ok(restart.disabled, "not while a change is being written");
  restart.click();
  assert.equal(m.ipc.calls().filter(c => c.cmd === "app_relaunch").length, 0);
  await tick();
  edit(m, "name", "Half typed");
  assert.ok(restart.disabled, "not while a typed value is unsaved");
  assert.match(q(m, '[data-role="integration-restart"]').textContent, /Save or cancel/);
  cancel(m, "name").click();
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
  const off = (k) => field(m, `exp_${k}`).hasAttribute("disabled");
  assert.ok(off("drag_native"));
  assert.ok(!off("ble"));
  assert.ok(off("wayland"));
  const bleCell = (status) => ({ os: "macos", role: "both", feature: "clipboard_text", route: "ble", status });
  m.panel.update({ ...m.raw.state, support: [bleCell("not-in-build")] });
  assert.ok(off("ble"));
  assert.equal(q(m, '[data-support="ble"]').textContent, "Unavailable in this build");
  m.panel.update({ ...m.raw.state, support: [bleCell("pending-validation")] });
  assert.ok(!off("ble"));
  assert.ok(off("drag_native"));
});

// U-1 (review akhir ulang 1): sel BLE `not-in-build` tidak boleh mencemari label fitur lain.
test("U-1: tidak-ada-di-build hanya memengaruhi label rute ble", async () => {
  const m = await open();
  const label = (k) => q(m, `[data-support="${k}"]`).textContent;
  const cap = (route, status) => ({ os: "macos", role: "controller", feature: "capture", route, status });
  m.panel.update({ ...m.raw.state, support: [cap("lan", "pending-validation"), cap("ble", "not-in-build")] });
  assert.equal(label("controller"), "Not yet verified on real computers");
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

test("Unchanged rows, IME confirmation and repeated Enter never save an edit", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  assert.ok(editor(m, "name").hidden);
  save(m, "name").click();
  edit(m, "port", "024832");
  assert.ok(editor(m, "port").hidden, "the same port with a leading zero is not a change");
  field(m, "port").dispatch("keydown", { key: "Enter" });
  edit(m, "name", "New computer");
  assert.ok(!editor(m, "name").hidden && !save(m, "name").hasAttribute("aria-disabled"));
  for (const k of ["port", "name"]) {
    for (const event of [{ isComposing: true }, { keyCode: 229 }, { repeat: true }, { defaultPrevented: true }]) {
      field(m, k).dispatch("keydown", { key: "Enter", ...event, preventDefault() { assert.fail("IME or repeat was intercepted"); } });
    }
  }
  await tick();
  assert.equal(setCalls(m).length, 0);
  save(m, "name").click();
  await tick();
  assert.deepEqual(setCalls(m)[0].args.patch, { name: { before: rawSettings().name, after: "New computer" } });
  assert.ok(editor(m, "name").hidden);
  save(m, "name").click();
  assert.equal(setCalls(m).length, 1);
});

test("Escape cancels a typed edit but leaves an unchanged field and the IME alone", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  const press = (extra = {}) => {
    let prevented = false;
    field(m, "name").dispatch("keydown", { key: "Escape", preventDefault() { prevented = true; }, ...extra });
    return prevented;
  };
  assert.equal(press(), false);
  edit(m, "name", "Half typed");
  press({ isComposing: true });
  assert.equal(field(m, "name").value, "Half typed");
  assert.equal(press(), true);
  assert.equal(field(m, "name").value, rawSettings().name);
  assert.ok(editor(m, "name").hidden);
  assert.equal(setCalls(m).length, 0);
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
test("Save and Cancel appear in the edited row only, and the port explains its effect", async () => {
  const m = await open();
  const portNote = q(m, '[data-role="port-note"]');
  assert.ok(editor(m, "name").hidden && editor(m, "port").hidden && portNote.hidden);
  edit(m, "name", "New name");
  assert.ok(!editor(m, "name").hidden && editor(m, "port").hidden);
  assert.equal(save(m, "name").getAttribute("aria-label"), "Save computer name");
  assert.ok(portNote.hidden, "the port was not touched");
  edit(m, "port", "25000");
  assert.ok(!portNote.hidden);
  assert.equal(field(m, "port").getAttribute("aria-describedby"), "settings-port-note");
  edit(m, "port", String(rawSettings().port));
  assert.ok(portNote.hidden, "back to the saved port");
  edit(m, "name", rawSettings().name);
  assert.ok(editor(m, "name").hidden, "back to the saved name");
  // A restored value is no longer an edit: follow changes from elsewhere.
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), port: 30112 } });
  assert.equal(field(m, "port").value, "30112");
  assert.ok(editor(m, "port").hidden && portNote.hidden);
  edit(m, "port", "030112");
  assert.ok(portNote.hidden && editor(m, "port").hidden);
});

test("choosing the saved folder again writes nothing and still follows outside changes", async () => {
  const m = await open();
  const saved = rawSettings().receive_dir;
  m.ipc.useFake({ state: m.raw.state, handlers: { pick_receive_dir: () => ({ path: saved, label: "x" }), settings_set: () => undefined } });
  q(m, '[data-action="pick-dir"]').click();
  await tick();
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), receive_dir: "/review/new" } });
  await tick();
  assert.equal(setCalls(m).length, 0);
  assert.equal(field(m, "receive_dir").textContent, "/review/new");
});

test("the last folder chosen during a write wins, even with an old snapshot in between", async () => {
  const m = await open();
  const a = rawSettings().receive_dir;
  let pickPath = "/review/B";
  const writes = [];
  m.ipc.useFake({ state: m.raw.state, handlers: {
    pick_receive_dir: () => ({ path: pickPath, label: "x" }),
    settings_set: ({ patch }) => new Promise(resolve => writes.push({ patch, resolve })),
  } });
  q(m, '[data-action="pick-dir"]').click(); // A -> B
  await tick();
  pickPath = a;
  q(m, '[data-action="pick-dir"]').click(); // back to A while B is being written
  await tick();
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), receive_dir: a } }); // the state before the write
  assert.equal(writes.length, 1);
  writes[0].resolve();
  await tick();
  assert.deepEqual(writes[1].patch, { receive_dir: { before: "/review/B", after: a } });
  assert.match(m.panel.restartBlock(), /finish saving/);
  writes[1].resolve();
  await tick();
  assert.ok(field(m, "receive_dir").textContent.includes(a));
  assert.equal(writes.length, 2);
  assert.equal(m.panel.restartBlock(), null);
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

test("Cancel clears the update warning without starting an installation", async () => {
  const installs = [];
  const m = await open({ ctx: { os: "macos", ipc: updateIpc(installs) } });
  const status = q(m, '[data-role="app-update-status"]');
  edit(m, "name", "Draft");
  await clickInstall(m);
  assert.match(status.textContent, /Save or cancel/);
  cancel(m, "name").click();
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
  save(m, "name").click(); // mengirim B
  edit(m, "name", a); // kembali ke A selagi IPC berjalan
  release();
  await tick();
  assert.ok(!editor(m, "name").hidden, "A masih berbeda dari B yang tersimpan");
  // Snapshot sesudah Simpan memuat B (desktop memperbarui snapshot tersimpannya saat
  // settings_set berhasil, jadi snapshot yang dipancarkan ulang pun memuat B).
  await clickInstall(m);
  assert.deepEqual(installs, [], "pembaruan tidak dipasang selama ada perubahan");
  // Snapshot yang memuat B mengonfirmasi; formulir tetap A sebagai suntingan.
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), name: "B" } });
  assert.ok(!editor(m, "name").hidden);
  assert.equal(field(m, "name").value, a);
});

test("a switch changed while the name is being saved is written afterwards", async () => {
  const m = await open();
  const release = holdSave(m);
  edit(m, "name", "New name");
  save(m, "name").click();
  // The snapshot turns the switch on, and the user turns it off before the reply.
  m.panel.update({ ...m.raw.state, settings: { ...rawSettings(), controller: true } });
  edit(m, "controller", false);
  assert.equal(m.sent.length, 1);
  release();
  await tick();
  assert.deepEqual(m.sent[1], { controller: { before: true, after: false } });
  assert.equal(field(m, "controller").checked, false);
});

test("nothing can be changed before the saved settings are known", async () => {
  let loaded;
  const hold = { get: new Promise((r) => { loaded = r; }) };
  const m = await mountPanel("settings", { ctx: { os: "macos", state: { get: () => null }, ipc: updateIpc([], hold) } });
  await tick();
  for (const f of ["name", "port", "controller", "chord_key", "exp_ble"]) assert.ok(field(m, f).hasAttribute("disabled"), f);
  assert.ok(q(m, '[data-action="pick-dir"]').hasAttribute("disabled"));
  loaded(rawSettings());
  await tick();
  assert.equal(field(m, "name").value, rawSettings().name);
  for (const f of ["name", "port", "controller", "chord_key"]) assert.ok(!field(m, f).hasAttribute("disabled"), f);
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
  save(m, "name").click(); // dikirim pada revisi 5
  edit(m, "name", a); // kembali ke A selagi IPC berjalan
  release();
  await tick();
  // Snapshot A yang mengantre sebelum engine menerapkan Simpan (revisi 5) tiba sesudah balasan.
  m.panel.update(snap(a, 5));
  assert.ok(!editor(m, "name").hidden, "A masih berbeda dari B yang tersimpan");
  await clickInstall(m);
  assert.deepEqual(installs, [], "pembaruan ditahan");
  // Snapshot berevisi 6 memuat B (hasil Simpan): A tetap perubahan.
  m.panel.update(snap("B", 6));
  assert.ok(!editor(m, "name").hidden);
  assert.equal(field(m, "name").value, a);
  // Perubahan luar yang lebih baru (revisi 7) diikuti setelah suntingan dikembalikan.
  edit(m, "name", "B");
  m.panel.update(snap("Dari luar", 7));
  assert.equal(field(m, "name").value, "Dari luar");
  assert.ok(editor(m, "name").hidden);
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
  save(m, "name").click(); // panel melihat revisi 5; engine sudah di revisi 6 (tray)
  edit(m, "name", a);
  release({ settings_rev: 7 }); // engine menerapkan Simpan pada revisi 7
  await tick();
  m.panel.update(snap(a, 6)); // snapshot revisi 6 (sebelum Simpan) tiba sesudah balasan
  assert.ok(!editor(m, "name").hidden, "A masih berbeda dari B yang tersimpan");
  await clickInstall(m);
  assert.deepEqual(installs, [], "pembaruan ditahan");
  m.panel.update(snap("B", 7));
  assert.ok(!editor(m, "name").hidden);
  assert.equal(field(m, "name").value, a);
});

test("a late reply never replaces a newer snapshot", async () => {
  let release;
  const hold = { settings: new Promise((resolve) => { release = resolve; }) };
  const m = await open({ ctx: { os: "macos", ipc: updateIpc([], hold) } });
  m.panel.update({ ...m.raw.state, settings: rawSettings(), settings_rev: 5 });
  edit(m, "name", "Saved name");
  save(m, "name").click();
  edit(m, "name", "Next edit");
  m.panel.update({
    ...m.raw.state,
    settings: { ...rawSettings(), controller: false, name: "Saved name" },
    settings_rev: 7,
  });
  release({ settings_rev: 6 });
  await tick();
  assert.equal(field(m, "controller").checked, false);
  assert.equal(field(m, "name").value, "Next edit");
  assert.ok(!editor(m, "name").hidden);
});

test("spasi yang sedang diketik di nama tidak dihapus oleh snapshot lain", async () => {
  const m = await open();
  const base = rawSettings().name;
  edit(m, "name", `${base} `);
  m.panel.update({ ...m.raw.state, settings: rawSettings() }); // snapshot lain (mis. progres transfer)
  assert.equal(field(m, "name").value, `${base} `);
  edit(m, "name", `${base} Utama`);
  save(m, "name").click();
  await tick();
  assert.equal(setCalls(m).at(-1).args.patch.name.after, `${base} Utama`);
});

// ---- audit UI/UX 3 ----
test("an invalid value marks and focuses its own field, and clears again once it passes", async () => {
  const m = await open();
  const seen = [];
  for (const f of ["name", "port", "chord_key"]) field(m, f).focus = () => seen.push(f);
  const attempt = key => { save(m, key).click(); return tick(); };
  const invalid = () => ["name", "port", "chord_key"].filter((f) => field(m, f).getAttribute("aria-invalid") === "true");
  edit(m, "name", "   ");
  edit(m, "port", "0");
  await attempt("name");
  assert.deepEqual(invalid(), ["name"]);
  await attempt("port");
  assert.deepEqual(invalid(), ["name", "port"]);
  assert.deepEqual(seen, ["name", "port"]);
  edit(m, "name", "ok");
  assert.deepEqual(invalid(), ["port"], "typing clears the mark");
  edit(m, "port", "80");
  for (const k of ["ctrl", "alt", "shift", "meta"]) edit(m, `chord_${k}`, false);
  await attempt("chord");
  assert.deepEqual(invalid(), ["chord_key"]);
  assert.equal(setCalls(m).length, 0);
  edit(m, "chord_ctrl", true);
  edit(m, "chord_shift", true);
  await attempt("chord");
  assert.deepEqual(invalid(), []);
  assert.deepEqual(seen, ["name", "port", "chord_key"], "a valid save does not move focus");
  assert.deepEqual(setCalls(m).map(c => Object.keys(c.args.patch)), [["chord"]]);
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
    save(m, "port").click();
    if (noticeFirst) m.panel.listenFailed("Port is busy");
    reply({settings_rev: 3});
    await tick();
    if (!noticeFirst) m.panel.listenFailed("Port is busy");
    m.panel.update({...m.raw.state, settings: {...old, port: 25101}, settings_rev: 3});
    const status = q(m, '[data-role="listener"]');
    const retry = q(m, '[data-action="retry-listener"]');
    assert.match(status.textContent, /24832.*25101.*Port is busy/);
    assert.equal(q(m, '[data-get-help="listening"]').hidden, false);

    edit(m, "port", "25102");
    retry.click();
    assert.equal(retried, 0, "the port being edited is not the one to retry");
    edit(m, "port", "25101");
    edit(m, "name", "Local draft");
    retry.click();
    await tick();
    assert.equal(retried, 1);
    m.panel.update({...m.raw.state, me: {...m.raw.state.me, port: 25101}, settings: {...old, port: 25101}, settings_rev: 3});
    assert.equal(retry.hidden, true);
    assert.equal(status.textContent, "Listening on port 25101.");
    assert.equal(q(m, '[data-get-help="listening"]').hidden, true);
    assert.equal(field(m, "name").value, "Local draft");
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
    save(m, "name").click();
    await tick();
    assert.deepEqual(Object.keys(setCalls(m)[0].args.patch), ["name"]);
  }
});

test("a busy shared pointer explains how to stop sharing before any download", async () => {
  const reason = "Another computer is following this pointer. Turn off shared pointer in Settings.";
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
    fail(Error("computer in use"));
    await tick();
    enabled();
    assert.ok(field(m, "exp_ble").hasAttribute("disabled"));
    assert.match(action === "app-update" ? q(m, '[data-role="app-update-status"]').textContent : err(m, "restart"), /computer in use/);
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
  await tick();
  assert.equal(setCalls(m).length, 0);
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
  assert.match(hint.textContent, /capture needs system permission/i);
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
const checkButton = m => q(m, '[data-action="check-settings"]');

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
  return { m, base, writes, checks, publish, advance };
}

for (const timing of ["event", "read", "late"]) {
  for (const result of ["reply", "error"]) {
    test("a slow save uses the confirmed revision and keeps later edits " + timing + " " + result, async t => {
      const { m, writes, checks, advance, publish } = await delayedSettings(t);
      edit(m, "name", "First");
      save(m, "name").click();
      edit(m, "name", "Second");
      if (timing === "event") publish({ name: "First" });
      await advance(5100);
      if (timing !== "event") {
        assert.equal(checks.length, 1);
        if (timing === "read") publish({ name: "First" });
        checks[0].resolve();
        await settleSettings();
        if (timing === "late") {
          assert.ok(checkButton(m));
          assert.equal(save(m, "name").getAttribute("aria-disabled"), "true");
          publish({ name: "First" });
        }
      } else assert.equal(checks.length, 0);
      assert.ok(!checkButton(m) && err(m, "name") === "");
      assert.ok(!save(m, "name").hasAttribute("aria-busy") && !save(m, "name").hasAttribute("aria-disabled"));
      assert.ok(!editor(m, "name").hidden);
      assert.equal(field(m, "name").value, "Second");
      assert.equal(writes.length, 1);
      assert.match(m.panel.restartBlock(), /save or cancel/i);
      save(m, "name").click();
      assert.deepEqual(writes[1].patch, { name: { before: "First", after: "Second" } });
      if (result === "error") writes[0].reject(new Error("old result"));
      else writes[0].resolve({ settings_rev: 5, settings: { ...rawSettings(), name: "First" } });
      await settleSettings();
      assert.equal(err(m, "name"), "");
      assert.equal(save(m, "name").getAttribute("aria-busy"), "true");
      writes[1].resolve({ settings_rev: 6, settings: { ...rawSettings(), name: "Second" } });
      await settleSettings();
      assert.equal(field(m, "name").value, "Second");
      assert.equal(m.panel.restartBlock(), null);
      assert.equal(writes.length, 2);
    });
  }
}

test("a slow save needs the entire submitted shortcut and a newer revision", async t => {
  const { m, base, writes, checks, advance, publish } = await delayedSettings(t);
  const chord = { ...base.chord, meta: !base.chord.meta, key: "KeyQ" };
  edit(m, "chord_meta", chord.meta);
  edit(m, "chord_key", chord.key);
  save(m, "chord").click();
  publish({ chord }, 4);
  await advance(5100);
  assert.equal(checks.length, 1);
  publish({ chord: { ...base.chord, key: "KeyQ" } }, 5);
  checks[0].resolve();
  await settleSettings();
  const check = checkButton(m);
  assert.ok(check && save(m, "chord").getAttribute("aria-disabled") === "true");
  assert.match(err(m, "chord"), /couldn’t confirm.*edit is still here/i);
  assert.equal(check.getAttribute("aria-describedby"), "settings-error-chord");
  const summary = field(m, "chord_key").closest("details").querySelector("summary");
  summary.focus = () => { m.doc.activeElement = summary; };
  m.doc.activeElement = check;
  check.click();
  check.click();
  save(m, "chord").click();
  assert.equal(checks.length, 2);
  assert.equal(writes.length, 1);
  publish({ chord, clipboard_paused: true }, 6);
  checks[1].reject(new Error("superseded read"));
  await settleSettings();
  assert.ok(!checkButton(m) && editor(m, "chord").hidden);
  assert.ok(m.doc.activeElement === summary);
  assert.equal(m.panel.restartBlock(), null);
  assert.equal(err(m, "chord"), "");
  assert.equal(writes.length, 1);
});

for (const late of ["nothing", "accepted", "rejected"]) {
  test("an unanswered switch shows the saved value until it is checked, without a second write: " + late, async t => {
    const { m, base, writes, checks, advance, publish } = await delayedSettings(t);
    const box = field(m, "autostart");
    let check;
    box.focus = () => { m.doc.activeElement = box; };
    Element.prototype.focus = function () { m.doc.activeElement = this; };
    t.after(() => { delete Element.prototype.focus; });
    m.doc.activeElement = box;
    edit(m, "autostart", true);
    assert.equal(box.checked, true);
    await advance(5100);
    checks[0].reject(new Error("private detail"));
    await settleSettings();
    check = checkButton(m);
    assert.equal(box.checked, false);
    assert.ok(box.hasAttribute("disabled"));
    assert.match(err(m, "autostart"), /couldn’t confirm.*last saved value/i);
    assert.doesNotMatch(m.root.textContent, /private detail/);
    assert.ok(m.doc.activeElement === check, "the disabled switch passes focus on");
    assert.equal(m.panel.restartBlock(), null, "an unresponsive engine must not block a restart");
    edit(m, "diagnostics", false);
    assert.deepEqual(writes.map(w => Object.keys(w.patch)), [["autostart"], ["diagnostics"]], "other settings go on");
    writes[1].resolve({ settings_rev: 5, settings: { ...base, diagnostics: false } });
    await settleSettings();
    if (late === "accepted") {
      writes[0].resolve({ settings_rev: 6, settings: { ...base, diagnostics: false, autostart: true } });
      await settleSettings();
      assert.equal(box.checked, true);
      assert.equal(err(m, "autostart"), "");
    } else if (late === "rejected") {
      writes[0].reject(new Error("The sign-in item is locked."));
      await settleSettings();
      assert.equal(box.checked, false);
      assert.match(err(m, "autostart"), /sign-in item is locked/);
    } else {
      check.click();
      checks[1].reject(new Error("offline"));
      await settleSettings();
      assert.match(err(m, "autostart"), /couldn’t read the saved settings/i);
      assert.ok(checkButton(m) === check && !check.hasAttribute("aria-busy"));
      check.click();
      publish({ diagnostics: false }, 5);
      checks[2].resolve();
      await settleSettings();
      assert.equal(box.checked, false);
      assert.match(err(m, "autostart"), /isn’t in the saved settings/i);
      writes[0].resolve({ settings_rev: 4 });
      await settleSettings();
      assert.equal(box.checked, false);
    }
    assert.ok(!checkButton(m) && !box.hasAttribute("disabled"));
    assert.ok(m.doc.activeElement === box);
    assert.equal(writes.length, 2);
  });
}

test("a slow save drops the pending status on unmount without checking or writing again", async t => {
  const { m, writes, checks, advance, publish } = await delayedSettings(t);
  edit(m, "name", "First");
  save(m, "name").click();
  edit(m, "autostart", true);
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
  const { m, writes, checks, advance, publish } = await delayedSettings(t);
  edit(m, "name", "First");
  save(m, "name").click();
  publish({ name: "First" }, 5);
  publish({ name: "Later" }, 6);
  await advance(5100);
  assert.equal(m.panel.restartBlock(), null);
  assert.equal(field(m, "name").value, "Later");
  assert.ok(editor(m, "name").hidden);
  assert.equal(checks.length, 0);
  writes[0].resolve({ settings_rev: 5, settings: { ...rawSettings(), name: "First" } });
  await settleSettings();
  assert.equal(field(m, "name").value, "Later");
  assert.equal(writes.length, 1);
});

for (const first of ["timeout", "failure", "missing"]) {
  test("loading settings can be retried after " + first, async t => {
    const calls = [], initial = rawSettings();
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const m = await mountPanel("settings", { ctx: { os: "macos", state: { get: () => null }, ipc: { invoke(cmd) {
      if (cmd === "settings_get") return new Promise((resolve, reject) => calls.push({ resolve, reject }));
      return Promise.resolve(null);
    } } } });
    t.after(() => m.panel.unmount());
    const retry = q(m, '[data-action="reload-settings"]');
    const name = field(m, "name");
    assert.ok(retry.closest("[hidden]"));
    if (first === "timeout") t.mock.timers.tick(8100);
    else if (first === "failure") calls[0].reject(new Error("private detail"));
    else calls[0].resolve(null);
    await settleSettings();
    assert.ok(!retry.closest("[hidden]"));
    assert.match(q(m, '[data-role="settings-load-status"]').textContent, /could not load/i);
    assert.doesNotMatch(m.root.textContent, /private detail/);
    assert.ok(name.hasAttribute("disabled"));
    m.doc.activeElement = retry;
    name.focus = () => { m.doc.activeElement = name; };
    retry.click();
    retry.click();
    assert.equal(calls.length, 2);
    calls[1].resolve({ ...initial, name: "Office", port: 28008 });
    await settleSettings();
    assert.ok(m.doc.activeElement === name && !name.hasAttribute("disabled"));
    assert.equal(name.value, "Office");
    assert.equal(field(m, "port").value, "28008");
    assert.ok(retry.closest("[hidden]"));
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

for (const mode of ["match", "legacy", "no update", "read failed", "edit again", "old snapshot"]) {
  test("a save with no starting revision can be reviewed without replay " + mode, async t => {
    const initial = rawSettings();
    const proposed = { ...initial, name: "Studio" };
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
        const settings = reads === 1 && mode === "old snapshot" ? initial : proposed;
        m.panel.update({ ...m.raw.state, settings: structuredClone(settings), settings_rev: mode === "legacy" ? null : 11 + reads });
      } },
    } });
    t.after(() => m.panel.unmount());
    t.mock.timers.enable({ apis: ["setTimeout"] });
    edit(m, "name", "Studio");
    save(m, "name").click();
    assert.equal(writes.length, 1);
    if (mode === "edit again") edit(m, "name", "Still typing");
    if (mode === "no update") {
      m.panel.update({ ...m.raw.state, settings: { ...proposed }, settings_rev: 11 });
      assert.equal(save(m, "name").getAttribute("aria-busy"), "true");
    }
    t.mock.timers.tick(5100);
    await settleSettings();
    const twice = ["no update", "read failed", "old snapshot"].includes(mode);
    if (twice) {
      const check = checkButton(m);
      assert.ok(check);
      check.click();
      check.click();
      await settleSettings();
    }
    assert.equal(reads, twice ? 2 : 1);
    assert.equal(writes.length, 1);
    assert.ok(!checkButton(m) && !save(m, "name").hasAttribute("aria-busy"));
    writes[0].reject(new Error("old failure"));
    await settleSettings();
    assert.equal(err(m, "name"), "");
    assert.equal(field(m, "name").value, mode === "edit again" ? "Still typing" : "Studio");
    assert.equal(editor(m, "name").hidden, mode !== "edit again");
    if (mode === "edit again") {
      save(m, "name").click();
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
  save(m, "name").click();
  assert.equal(writes, 1);
  const publish = settings_rev => m.panel.update({ ...m.raw.state, settings_rev, settings: { ...base, name: "Desk" } });
  publish(11);
  publish(12);
  assert.equal(save(m, "name").getAttribute("aria-busy"), "true");
  publish(13);
  assert.notEqual(save(m, "name").getAttribute("aria-busy"), "true");
  assert.ok(editor(m, "name").hidden);
});

for (const state of ["unchanged", "unrelated", "different name"]) {
  for (const late of ["accepted", "rejected"]) {
    test(`after a check, an unconfirmed name can be saved again ${state} ${late}`, async t => {
      const { m, writes, checks, advance, publish, base } = await delayedSettings(t);
      edit(m, "name", "East");
      save(m, "name").click();
      edit(m, "name", "West");
      await advance(5100);
      checks[0].reject(new Error("offline"));
      await settleSettings();
      checkButton(m).click();
      if (state === "unchanged") publish({}, 4);
      if (state === "unrelated") publish({ clipboard_paused: true });
      if (state === "different name") publish({ name: "Other" });
      checks[1].resolve();
      await settleSettings();
      assert.ok(!checkButton(m));
      assert.match(err(m, "name"), /isn’t in the saved settings/i);
      assert.equal(field(m, "name").value, "West");
      assert.ok(!save(m, "name").hasAttribute("aria-disabled"));
      assert.equal(writes.length, 1);
      if (state === "different name") {
        cancel(m, "name").click();
        assert.equal(field(m, "name").value, "Other");
        assert.equal(m.panel.restartBlock(), null);
        edit(m, "name", "South");
      }
      save(m, "name").click();
      const after = state === "different name" ? "South" : "West";
      assert.deepEqual(writes[1].patch, { name: { before: state === "different name" ? "Other" : base.name, after } });
      if (late === "accepted") writes[0].resolve({ settings_rev: 6, settings: { ...base, name: "East" } });
      else writes[0].reject(new Error("old result"));
      await settleSettings();
      assert.equal(err(m, "name"), "");
      assert.equal(save(m, "name").getAttribute("aria-busy"), "true");
      assert.equal(field(m, "name").value, after);
      writes[1].resolve({ settings_rev: 7, settings: { ...base, name: after } });
      await settleSettings();
      assert.equal(field(m, "name").value, after);
      assert.equal(m.panel.restartBlock(), null);
      assert.equal(writes.length, 2);
    });
  }
}

test("Cancel during an unconfirmed save shows the saved name and keeps the check", async t => {
  const { m, base, writes, checks, advance } = await delayedSettings(t);
  edit(m, "name", "East");
  save(m, "name").click();
  await advance(5100);
  checks[0].reject(new Error("offline"));
  await settleSettings();
  cancel(m, "name").click();
  assert.equal(field(m, "name").value, base.name);
  assert.ok(editor(m, "name").hidden && checkButton(m));
  assert.match(err(m, "name"), /last saved value/);
  assert.equal(writes.length, 1);
});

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

test("Network shows this computer's addresses and Tailscale, and leads to a connection check", async () => {
  const shown = [];
  const raw = readRawFixtures();
  raw.state.me.addresses = ["192.168.1.10", "10.0.0.4"];
  raw.state.me.listening = true;
  raw.state.me.tailscale = { state: "running", addresses: ["100.64.0.7"] };
  const m = await open({ raw, ctx: { os: "windows", show: (...args) => shown.push(args) } });
  m.panel.update(raw.state);
  const page = q(m, '[data-page="network"]');
  const listed = () => page.querySelectorAll("input").filter(i => i.hasAttribute("readonly")).map(i => i.value);
  assert.deepEqual(listed(), [`192.168.1.10:${raw.state.me.port}`, `10.0.0.4:${raw.state.me.port}`]);
  const tailscale = () => q(m, '[data-role="tailscale"]').textContent;
  assert.equal(tailscale(), "Tailscale is running · 100.64.0.7");
  q(m, '[data-action="check-address"]').click();
  assert.deepEqual(shown, [["connect", { manual: true }]]);
  // An address is only useful while this computer accepts connections.
  m.panel.update({ ...raw.state, me: { ...raw.state.me, listening: false, tailscale: { state: "stopped", addresses: ["100.64.0.7"] } } });
  assert.deepEqual(listed(), []);
  assert.equal(tailscale(), "Tailscale is stopped or signed out");
  m.panel.unmount();
});
