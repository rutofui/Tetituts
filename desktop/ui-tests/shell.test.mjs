import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { PANELS, UI_DIR, FIXTURES_DIR, Element, createDocument, readRawFixtures, mountPanel, setupFake, lib } from "./harness.mjs";

function walk(dir, out = []) {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) { walk(p, out); } else out.push(p);
  }
  return out;
}

for (const name of PANELS) {
  test(`panel ${name}: mount, update, unmount`, async () => {
    const m = await mountPanel(name);
    assert.equal(typeof m.panel.update, "function");
    assert.equal(typeof m.panel.unmount, "function");
    m.panel.update(m.raw.state);
    m.panel.unmount();
  });
}

test("ipc palsu: perintah tak dikenal -> belum_tersedia", async () => {
  const { ipc } = await setupFake();
  await assert.rejects(ipc.invoke("tidak_ada", {}), (e) => e.code === "belum_tersedia" && typeof e.message === "string");
  assert.deepEqual(await ipc.invoke("app_state"), readRawFixtures().state);
});

test("ipc palsu: handler fixture dan catatan panggilan", async () => {
  const { ipc, raw } = await setupFake();
  assert.deepEqual(await ipc.invoke("pair_with", { endpoint: { type: "ip", value: "1.2.3.4" } }), { attempt: raw.events.reply_attempt.attempt });
  assert.deepEqual(await ipc.invoke("settings_get"), raw.events.settings);
  assert.equal(ipc.calls().length, 2);
});

test("ipc: listen sinkron mengembalikan fungsi berhenti", async () => {
  const { ipc } = await setupFake();
  const got = [];
  const stop = ipc.listen("tetituts://notice", (p) => got.push(p));
  assert.equal(typeof stop, "function");
  ipc.emit("tetituts://notice", 1);
  stop();
  ipc.emit("tetituts://notice", 2);
  assert.deepEqual(got, [1]);
});

test("ipc nyata tanpa __TAURI__: ditolak belum_tersedia, listen aman", async () => {
  const ipc = await lib("ipc");
  ipc.useReal();
  await assert.rejects(ipc.invoke("app_state"), (e) => e.code === "belum_tersedia");
  ipc.listen("x", () => {})();
});

test("ipc nyata: listen sinkron walau listen Tauri asinkron", async () => {
  const ipc = await lib("ipc");
  ipc.useReal();
  let unlistened = 0;
  let cb;
  globalThis.__TAURI__ = {
    core: { invoke: async (c, a) => ({ c, a }) },
    event: { listen: (ev, fn) => { cb = fn; return new Promise((r) => setTimeout(() => r(() => { unlistened++; }), 5)); } },
  };
  try {
    const got = [];
    const stop = ipc.listen("e", (p) => got.push(p));
    stop();
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(unlistened, 1);
    assert.deepEqual(await ipc.invoke("a", { x: 1 }), { c: "a", a: { x: 1 } });
    cb({ payload: 7 });
  } finally {
    delete globalThis.__TAURI__;
  }
});

test("state.subscribe menerima event tetituts://state", async () => {
  const { ipc, state, raw } = await setupFake();
  const seen = [];
  const stopSub = state.subscribe((s) => seen.push(s));
  await state.start();
  assert.deepEqual(state.get(), raw.state);
  const next = { ...raw.state, me: { ...raw.state.me, name: "Baru" } };
  ipc.emit("tetituts://state", next);
  assert.equal(state.get().me.name, "Baru");
  assert.equal(seen.at(-1).me.name, "Baru");
  stopSub();
  state.reset();
});

test("state.start: event yang tiba sebelum snapshot tidak tertimpa snapshot lama", async () => {
  const { ipc, state, raw } = await setupFake();
  let release;
  const gate = new Promise((r) => { release = r; });
  ipc.useFake({ state: raw.state, handlers: { app_state: () => gate.then(() => raw.state) } });
  const seen = [];
  const stopSub = state.subscribe((s) => seen.push(s.me.name));
  const started = state.start();
  const fresh = { ...raw.state, me: { ...raw.state.me, name: "Segar" } };
  ipc.emit("tetituts://state", fresh);
  release();
  await started;
  assert.equal(state.get().me.name, "Segar");
  assert.deepEqual(seen, ["Segar"]);
  stopSub();
  state.reset();
});

test("state.start ulang: snapshot start() lama dibuang", async () => {
  const { ipc, state, raw } = await setupFake();
  let releaseOld;
  const gate = new Promise((r) => { releaseOld = r; });
  const old = { ...raw.state, me: { ...raw.state.me, name: "Lama" } };
  ipc.useFake({ state: raw.state, handlers: { app_state: () => gate.then(() => old) } });
  const first = state.start();
  ipc.useFake({ state: raw.state, handlers: {} });
  await state.start();
  releaseOld();
  await first;
  assert.deepEqual(state.get(), raw.state);
  state.reset();
});

test("harness membaca semua berkas fixtures/ipc", () => {
  const files = fs.readdirSync(FIXTURES_DIR).filter((f) => f.endsWith(".json"));
  assert.equal(files.length, 18);
  const raw = readRawFixtures();
  assert.ok(raw.state);
  assert.equal(Object.keys(raw.events).length, files.length - 1);
  for (const f of files) if (f !== "app_state.json") assert.ok(f.slice(0, -5) in raw.events);
});

test("fixture app_state_g3 memuat bidang aditif G2->G3 dalam bentuk yang dibaca panel", () => {
  const { state: old, events } = readRawFixtures();
  const g3 = events.app_state_g3;
  const hex64 = (s) => typeof s === "string" && /^[0-9a-f]{64}$/.test(s);
  const isPeerName = (n) => !!n && hex64(n.device) && typeof n.name === "string";
  assert.ok(g3.me.tailscale.detail === "NeedsLogin");
  assert.ok(g3.transfers.some((t) => isPeerName(t.origin) && t.relay === true));
  assert.ok(isPeerName(g3.clipboard.origin) && isPeerName(g3.clipboard.recipient));
  assert.ok(Array.isArray(g3.focus.evicted) && g3.focus.evicted.every(hex64));
  // Fixture lama: bidang aditif tidak ada (bawaan).
  assert.ok(!("detail" in old.me.tailscale) && !("evicted" in old.focus));
  assert.ok(old.transfers.every((t) => !("origin" in t) && !("relay" in t)));
  assert.ok(!("origin" in old.clipboard) && !("recipient" in old.clipboard));
});

test("hanya lib/ipc.js menyentuh __TAURI__; tidak ada import keluar desktop/ui/", () => {
  for (const f of walk(UI_DIR)) {
    if (!/\.(js|mjs|html|css)$/.test(f)) continue;
    const text = fs.readFileSync(f, "utf8");
    const rel = path.relative(UI_DIR, f);
    if (rel !== path.join("lib", "ipc.js") && !/^identify\./.test(rel)) {
      assert.ok(!text.includes("__TAURI__"), `${rel} memuat __TAURI__`);
    }
    if (/^identify\./.test(rel) || !/\.(js|mjs)$/.test(f)) continue;
    const specs = [...text.matchAll(/(?:import|export)\s[^'"`;]*?from\s*['"]([^'"]+)['"]|import\s*['"]([^'"]+)['"]|import\(\s*['"`]([^'"`]+)['"`]/g)].map((m) => m[1] ?? m[2] ?? m[3]);
    for (const s of specs) {
      if (s.startsWith("node:")) continue;
      assert.ok(s.startsWith("./") || s.startsWith("../"), `${rel}: impor bare ${s}`);
      const target = path.resolve(path.dirname(f), s.replace(/\$\{[^}]*\}/g, "x"));
      assert.ok(target === UI_DIR || target.startsWith(UI_DIR + path.sep), `${rel}: impor keluar ${s}`);
    }
  }
});

test("index.html: tepat satu section per panel, memuat app.js modul", () => {
  const html = fs.readFileSync(path.join(UI_DIR, "index.html"), "utf8");
  for (const p of PANELS) {
    const n = [...html.matchAll(new RegExp(`<section[^>]*data-panel="${p}"`, "g"))].length;
    assert.equal(n, 1, p);
  }
  assert.equal([...html.matchAll(/<section[^>]*data-panel=/g)].length, PANELS.length);
  assert.match(html, /<script type="module" src="app\.js"><\/script>/);
  assert.ok(!/<script(?![^>]*\bsrc=)/.test(html), "skrip inline");
  assert.deepEqual(JSON.parse(fs.readFileSync(path.join(UI_DIR, "package.json"), "utf8")), { type: "module" });
});

test("app.js dapat dimuat dengan DOM tiruan + backend palsu", async () => {
  const env = await setupFake();
  const app = await import(pathToFileURL(path.join(UI_DIR, "app.js")).href);
  const doc = createDocument();
  const main = doc.createElement("main");
  const local = doc.createElement("div");
  const name = doc.createElement("strong");
  local.setAttribute("data-local", "");
  name.setAttribute("data-local-name", "");
  local.append(name);
  doc.append(main, local);
  const shell = await app.start(doc);
  assert.deepEqual(Object.keys(shell.mounted).sort(), [...PANELS].sort());
  assert.equal(name.textContent, env.raw.state.me.name);
  assert.equal(local.hidden, false);
  // navigasi
  main.scrollTop = 250;
  doc.querySelector('[data-nav="settings"]').click();
  assert.equal(main.scrollTop, 0);
  assert.equal(doc.querySelector('[data-panel="settings"]').hidden, false);
  assert.equal(doc.querySelector('[data-panel="devices"]').hidden, true);
  // notify dan drop berkas
  shell.ctx.notify("halo");
  assert.equal(doc.querySelector("[data-notice]").textContent, "halo");
  const drops = [];
  shell.ctx.on_file_drop((p) => drops.push(p));
  env.ipc.emit("tauri://drag-drop", { paths: ["/a/b"] });
  assert.deepEqual(drops, [["/a/b"]]);
  shell.stop();
  env.state.reset();
});

// ---- WS-40/S3: K-15/K-18 (pairing_prompt), notify ber-panel, notice engine, drop native, K-09

async function boot(panels, { noTransfers = false } = {}) {
  const raw = readRawFixtures();
  if (noTransfers) raw.state.transfers = [];
  const env = await setupFake(raw);
  const app = await import(pathToFileURL(path.join(UI_DIR, "app.js")).href);
  const doc = createDocument(panels);
  const shell = await app.start(doc);
  return { env, shell, doc, visible: (p) => !doc.querySelector(`[data-panel="${p}"]`).hidden };
}

test("Keyboard navigation skips hidden views and moves focus without activating a destination", async t => {
  const { shell, doc, visible } = await boot(undefined, { noTransfers: true });
  t.after(() => shell.stop());
  for (const b of [...doc.querySelectorAll("[data-nav]"), ...doc.querySelectorAll("[data-view]")]) {
    b.focus = () => { doc.activeElement = b; };
  }
  const nav = name => doc.querySelector(`[data-nav="${name}"]`);
  const view = name => doc.querySelector(`[data-view="${name}"]`);
  const move = (key, extra = {}) => {
    let handled = false;
    doc.activeElement.dispatch("keydown", { key, preventDefault() { handled = true; }, ...extra });
    return handled;
  };
  nav("home").focus();
  assert.ok(move("ArrowUp"));
  assert.equal(doc.activeElement, nav("settings"));
  assert.ok(visible("home"));
  assert.ok(!move("ArrowRight", { altKey: true }));
  assert.ok(!move("Tab"));
  doc.activeElement.click();
  assert.ok(visible("settings"));
  view("settings").focus();
  view("onboarding").hidden = true;
  move("ArrowRight");
  assert.equal(doc.activeElement, view("connect"));
  move("Home");
  assert.equal(doc.activeElement, view("settings"));
  move("End");
  assert.equal(doc.activeElement, view("connect"));
  assert.ok(visible("settings"));
});

test("Success messages expire independently without clearing a pending transfer notice", async t => {
  const { shell, doc } = await boot(undefined, { noTransfers: true });
  t.after(() => shell.stop());
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const notice = doc.querySelector("[data-notice]");
  const toast = doc.querySelector("[data-toast]");
  shell.ctx.notify("Review a file", { panel: "transfer", label: "Review" });
  const first = shell.ctx.toast("Saved.");
  t.mock.timers.tick(1000);
  shell.ctx.toast("Copied.");
  first();
  t.mock.timers.tick(2300);
  assert.equal(toast.textContent, "Copied.");
  t.mock.timers.tick(1000);
  assert.equal(toast.textContent, "");
  assert.equal(notice.textContent, "Review a file");
  assert.ok(notice.querySelector('[data-action="notice-open"]'));
});

test("Tooltip fits the viewport, preserves descriptions and dismisses on Escape or scrolling", async t => {
  const { mountFeedback } = await lib("feedback");
  const doc = createDocument();
  doc.defaultView = { innerWidth: 260, innerHeight: 280 };
  const feedback = mountFeedback(doc);
  t.after(() => feedback.stop());
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const target = doc.querySelector("[data-nav]");
  target.setAttribute("data-tooltip", "Details");
  target.setAttribute("aria-describedby", "warning");
  target.getClientRects = () => [{}];
  target.getBoundingClientRect = () => ({ left: 222, top: 3, bottom: 37, width: 36 });
  target.matches = () => true;
  const tip = doc.querySelector('[role="tooltip"]');
  tip.offsetWidth = 105;
  tip.offsetHeight = 35;
  doc.dispatch("focusin", { target });
  t.mock.timers.tick(150);
  assert.equal(tip.textContent, "Details");
  assert.equal(tip.style.left, "147px");
  assert.equal(tip.style.top, "44px");
  assert.equal(target.getAttribute("aria-describedby"), "warning shell-tooltip");
  doc.dispatch("keydown", { key: "Escape" });
  assert.ok(tip.hidden);
  assert.equal(target.getAttribute("aria-describedby"), "warning");
  doc.dispatch("pointerover", { target });
  t.mock.timers.tick(460);
  assert.ok(!tip.hidden);
  doc.dispatch("scroll");
  assert.ok(tip.hidden);
  doc.dispatch("pointerover", { target, pointerType: "touch" });
  t.mock.timers.tick(460);
  assert.ok(tip.hidden);
});

test("Native drag state reaches Sharing subscribers only while subscribed", async t => {
  const { env, shell } = await boot(undefined, { noTransfers: true });
  t.after(() => shell.stop());
  const events = [];
  const off = shell.ctx.on_file_drop(paths => events.push(paths), active => events.push(active));
  env.ipc.emit("tauri://drag-enter", {});
  env.ipc.emit("tauri://drag-over", {});
  env.ipc.emit("tauri://drag-leave", {});
  env.ipc.emit("tauri://drag-over", {});
  env.ipc.emit("tauri://drag-drop", { paths: ["/example.txt"] });
  off();
  env.ipc.emit("tauri://drag-enter", {});
  assert.deepEqual(events, [true, false, true, false, ["/example.txt"]]);
});

test("K-15/K-18: pairing_prompt dari tab lain membuka Perangkat dan memfokuskan dialog", async () => {
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); };
  const { env, shell, doc, visible } = await boot(undefined, { noTransfers: true });
  try {
    doc.querySelector('[data-nav="settings"]').click();
    doc.querySelector('[data-view="connect"]').click();
    assert.ok(visible("connect") && !visible("devices"));
    env.ipc.emit("tetituts://pairing", { ...env.raw.events.event_pairing_prompt });
    await Promise.resolve();
    assert.ok(visible("devices") && !visible("connect"), "tab Perangkat tidak terbuka");
    const dlg = doc.querySelector('[data-panel="devices"]').querySelector('[role="dialog"]');
    assert.ok(dlg, "dialog did not render");
    assert.ok(focused.at(-1) === dlg, "fokus tidak pindah ke dialog");
    assert.ok(doc.querySelector('[data-panel="devices"]').querySelector('[data-field="code"]'));
    assert.equal(doc.querySelector("[data-notice]").querySelector('[data-action="notice-open"]'), null);
  } finally { delete Element.prototype.focus; shell.stop(); env.state.reset(); }
});

test("the network shortcut reveals the port editor before focusing it", async t => {
  const { env, shell, doc } = await boot();
  t.after(() => { shell.stop(); env.state.reset(); });
  const port = doc.querySelector('[data-panel="settings"]').querySelector('[data-field="port"]');
  port.focus = () => { if (port.closest("details")?.open) doc.activeElement = port; };
  shell.ctx.show("settings", { network: true });
  assert.ok(doc.activeElement === port);
});

test("Wayland help reveals disabled builds and focuses the switch only when it is available", async t => {
  const { env, shell, doc } = await boot();
  t.after(() => { shell.stop(); env.state.reset(); });
  const toggle = doc.querySelector('[data-panel="settings"]').querySelector('[data-field="exp_wayland"]');
  const state = { ...env.raw.state, backends:{session:"wayland", wayland:false, caps:[]} };
  const render = status => env.ipc.emit(env.ipc.EVENTS.state, { ...state,
    support:[{os:"linux_wayland", route:"lan", feature:"capture", status}] });
  render("not-in-build");
  const box = toggle.closest("details");
  const summary = box.querySelector("summary");
  summary.focus = () => { doc.activeElement = summary; };
  toggle.focus = () => { doc.activeElement = toggle; };
  shell.ctx.show("settings", { wayland:true });
  assert.ok(box.open && doc.activeElement === summary);
  shell.ctx.show("home");
  render("pending-validation");
  shell.ctx.show("settings", { wayland:true });
  assert.ok(doc.activeElement === toggle);
  assert.equal(env.ipc.calls().filter(c => c.cmd === "settings_set").length, 0);
});

test("the shared pointer shortcut focuses its setting without changing the switch", async t => {
  const { env, shell, doc, visible } = await boot();
  t.after(() => { shell.stop(); env.state.reset(); });
  const toggle = doc.querySelector('[data-panel="settings"]').querySelector('[data-field="shared_pointer"]');
  const before = toggle.checked;
  toggle.focus = () => { doc.activeElement = toggle; };
  shell.ctx.show("settings", { sharedPointer: true });
  assert.ok(visible("settings"));
  assert.ok(doc.activeElement === toggle);
  assert.equal(toggle.checked, before);
  const help = doc.querySelector('[data-role="shared-pointer-note"]').closest("details");
  if (help) assert.equal(help.open, true);
});

test("pairing_result dan event pairing lain tidak memindahkan tab", async () => {
  const { env, shell, doc, visible } = await boot();
  doc.querySelector('[data-nav="settings"]').click();
  env.ipc.emit("tetituts://pairing", env.raw.events.event_pairing_review);
  assert.ok(visible("settings") && !visible("devices"));
  assert.equal(doc.querySelector('[role="dialog"]'), null);
  assert.ok(!env.ipc.calls().some(c => c.cmd === "pairing_confirm"));
  env.ipc.emit("tetituts://pairing", { type: "pairing_result", attempt: 1, ok: false, peer: null, why: "failed" });
  assert.ok(visible("settings") && !visible("devices"));
  shell.stop();
  env.state.reset();
});

test("ctx.notify(text, {panel}): teks tampil, tombol Buka membuka panel; tanpa panel tombol hilang", async () => {
  const { env, shell, doc, visible } = await boot();
  const notice = doc.querySelector("[data-notice]");
  doc.querySelector('[data-nav="settings"]').click();
  shell.ctx.notify("Ada permintaan", { panel: "layout" });
  assert.equal(notice.textContent, "Ada permintaan");
  assert.ok(visible("settings") && !visible("layout"), "notify tidak boleh merebut navigasi");
  const open = notice.querySelector('[data-action="notice-open"]');
  assert.ok(open && open.textContent === "Open");
  open.click();
  assert.ok(visible("layout") && !visible("settings"));
  // panel tak dikenal diabaikan; textContent membuang tombol lama (harness meniru DOM)
  shell.ctx.notify("biasa", { panel: "tidak_ada" });
  assert.equal(notice.textContent, "biasa");
  assert.equal(notice.querySelectorAll("button").filter((b) => b.getAttribute("data-action") === "notice-open").length, 0);
  shell.stop();
  env.state.reset();
});

test("versi baru ditandai di navigasi dan tombol pemberitahuan memfokuskan kartu pembaruan", async () => {
  const env = await setupFake();
  const app = await import(pathToFileURL(path.join(UI_DIR, "app.js")).href);
  const doc = createDocument(["devices", "settings"]);
  doc.querySelector('[data-panel="settings"]').hidden = true;
  let finishCheck;
  const pending = new Promise((resolve) => { finishCheck = resolve; });
  env.ipc.useFake({
    ...env.fake,
    handlers: {
      ...env.fake.handlers,
      app_update_info: () => ({ version: "0.1.4", enabled: true }),
      app_update_check: () => pending,
    },
  });
  const shell = await app.start(doc);
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); };
  try {
    const notice = doc.querySelector("[data-notice]");
    finishCheck("0.1.5");
    await new Promise((resolve) => setTimeout(resolve, 0));
    assert.match(doc.querySelector('[data-nav="settings"]').getAttribute("aria-label"), /0.1.5/);
    assert.equal(notice.textContent, "Tetituts 0.1.5 is available.");
    notice.querySelector('[data-action="notice-open"]').click();
    assert.ok(!doc.querySelector('[data-panel="settings"]').hidden);
    assert.ok(focused.at(-1) === doc.querySelector("[data-app-updates]"));
    assert.equal(notice.textContent, "");

    shell.ctx.notify("Notifikasi kiriman masuk", { panel: "transfer" });
    shell.ctx.notify("Pembaruan tersedia", { panel: "settings", ifIdle: true });
    assert.equal(notice.textContent, "Notifikasi kiriman masuk");
  } finally {
    delete Element.prototype.focus;
    shell.stop();
    env.state.reset();
  }
});

test("event tetituts://notice tampil di wilayah notice", async () => {
  const { env, shell, doc } = await boot();
  env.ipc.emit("tetituts://notice", { type: "notice", code: "belum_tersedia", message: "Berbagi unavailable." });
  assert.equal(doc.querySelector("[data-notice]").textContent, "Berbagi unavailable.");
  env.ipc.emit("tetituts://notice", { type: "notice", code: "x" }); // tanpa pesan: diabaikan
  assert.equal(doc.querySelector("[data-notice]").textContent, "Berbagi unavailable.");
  shell.stop();
  const before = doc.querySelector("[data-notice]").textContent;
  env.ipc.emit("tetituts://notice", { message: "setelah stop" });
  assert.equal(doc.querySelector("[data-notice]").textContent, before);
  env.state.reset();
});

test("Notice awal yang dipancarkan saat app_state pertama tampil (listen Tauri asinkron)", async () => {
  const ipc = await lib("ipc");
  const state = await lib("state");
  const app = await import(pathToFileURL(path.join(UI_DIR, "app.js")).href);
  ipc.useReal();
  const handlers = {};
  const message = "Folder penerimaan X tidak dapat dipakai.";
  globalThis.__TAURI__ = {
    core: {
      invoke: async (c) => {
        // Backend nyata: flush_startup_notices memancarkan saat app_state pertama jendela main.
        if (c === "app_state") {
          handlers["tetituts://notice"]?.({ payload: { type: "notice", code: "folder_penerimaan", message } });
          return readRawFixtures().state;
        }
        throw { code: "belum_tersedia", message: c };
      },
    },
    // Pendengar baru berlaku setelah janji listen selesai (seperti plugin:event|listen).
    event: {
      listen: (ev, fn) => new Promise((r) => setTimeout(() => { handlers[ev] = fn; r(() => { delete handlers[ev]; }); }, 5)),
    },
  };
  let shell;
  try {
    const doc = createDocument([]);
    shell = await app.start(doc);
    assert.equal(doc.querySelector("[data-notice]").textContent, message);
  } finally {
    shell?.stop();
    delete globalThis.__TAURI__;
    ipc.useReal();
    state.reset();
  }
});

test("ipc: listen(...).ready selesai setelah pendengar terdaftar", async () => {
  const { ipc } = await setupFake();
  await ipc.listen("x", () => {}).ready;
  ipc.useReal();
  await ipc.listen("x", () => {}).ready; // tanpa __TAURI__
  let registered = false;
  globalThis.__TAURI__ = { event: { listen: () => new Promise((r) => setTimeout(() => { registered = true; r(() => {}); }, 5)) } };
  try {
    const stop = ipc.listen("x", () => {});
    assert.equal(registered, false);
    await stop.ready;
    assert.equal(registered, true);
    stop();
  } finally {
    delete globalThis.__TAURI__;
  }
});

test("drop berkas native (jalur nyata): tauri://drag-drop {paths, position} sampai ke ctx.on_file_drop", async () => {
  const ipc = await lib("ipc");
  const state = await lib("state");
  const app = await import(pathToFileURL(path.join(UI_DIR, "app.js")).href);
  ipc.useReal();
  const handlers = {};
  globalThis.__TAURI__ = {
    core: { invoke: async (c) => { if (c === "app_state") return readRawFixtures().state; throw { code: "belum_tersedia", message: c }; } },
    event: { listen: (ev, fn) => { handlers[ev] = fn; return Promise.resolve(() => { delete handlers[ev]; }); } },
  };
  let shell;
  try {
    shell = await app.start(createDocument([]));
    assert.equal(typeof handlers["tauri://drag-drop"], "function", "tidak mendengar tauri://drag-drop");
    const got = [];
    shell.ctx.on_file_drop((p) => got.push(p));
    handlers["tauri://drag-drop"]({ event: "tauri://drag-drop", id: 1, payload: { paths: ["/a/b.txt", "/c"], position: { x: 1, y: 2 } } });
    handlers["tauri://drag-drop"]({ payload: { paths: [], position: { x: 0, y: 0 } } }); // kosong diabaikan
    assert.deepEqual(got, [["/a/b.txt", "/c"]]);
    assert.equal(typeof handlers["tetituts://pairing"], "function");
    assert.equal(typeof handlers["tetituts://notice"], "function");
  } finally {
    shell?.stop();
    delete globalThis.__TAURI__;
    ipc.useReal();
    state.reset();
  }
});

test("K-09: satu event state = tepat satu update per panel (tanpa push ganda); snapshot lama tidak menimpa", async () => {
  const { env, shell } = await boot();
  const seen = [];
  const orig = shell.mounted.devices.update;
  shell.mounted.devices.update = (s) => { seen.push(s.me.name); return orig(s); };
  env.ipc.emit("tetituts://state", { ...env.raw.state, me: { ...env.raw.state.me, name: "Satu" } });
  assert.deepEqual(seen, ["Satu"]);
  shell.stop();
  env.state.reset();
});

test("notice capture_berhenti menampilkan tombol Buka menuju panel Izin sistem", async () => {
  const { env, doc, shell } = await boot();
  env.ipc.emit("tetituts://notice", {
    type: "notice",
    code: "capture_berhenti",
    message: "izin Pemantauan Input belum aktif",
  });
  const btn = doc.querySelector("[data-notice]").querySelector('[data-action="notice-open"]');
  assert.ok(btn !== null, "tombol Buka tersedia");
  btn.click();
  assert.equal(doc.querySelector('[data-panel="onboarding"]').hasAttribute("hidden"), false, "pindah ke panel onboarding");
  shell.stop();
  env.state.reset();
});

test("notice code identify diabaikan; tombol tutup membersihkan toast", async () => {
  const { env, shell, doc } = await boot(undefined, { noTransfers: true });
  env.ipc.emit("tetituts://notice", { type: "notice", code: "identify", message: "3;0=1,1=2" });
  const notice = doc.querySelector("[data-notice]");
  assert.equal(notice.textContent, "");
  shell.ctx.notify("Info sementara");
  assert.equal(notice.textContent, "Info sementara");
  const dismiss = notice.querySelector('[data-action="notice-dismiss"]');
  assert.ok(dismiss, "tombol tutup toast ada");
  dismiss.click();
  assert.equal(notice.textContent, "");
  shell.stop();
  env.state.reset();
});

test("state.start menunggu listen.ready sebelum memanggil app_state", async () => {
  const ipc = await lib("ipc");
  const state = await lib("state");
  ipc.useReal();
  const order = [];
  const rawState = readRawFixtures().state;
  globalThis.__TAURI__ = {
    core: {
      invoke: async (c) => {
        order.push(`invoke:${c}`);
        if (c === "app_state") return rawState;
        throw { code: "belum_tersedia", message: c };
      },
    },
    event: {
      listen: (ev) => new Promise((r) => setTimeout(() => {
        order.push(`ready:${ev}`);
        r(() => {});
      }, 5)),
    },
  };
  try {
    await state.start();
    assert.deepEqual(order, ["ready:tetituts://state", "invoke:app_state"]);
    assert.deepEqual(state.get(), rawState);
  } finally {
    state.reset();
    delete globalThis.__TAURI__;
    ipc.useReal();
  }
});

test("notifikasi dan navigasi tetap di bawah dialog pemasangan", async () => {
  const { env, shell, doc, visible } = await boot();
  try {
    env.ipc.emit("tetituts://pairing", env.raw.events.event_pairing_prompt);
    shell.ctx.notify("Ada kiriman", {panel: "transfer", label: "View transfer"});
    const open = doc.querySelector('[data-action="notice-open"]');
    assert.equal(open.textContent, "View transfer");
    open.click();
    env.ipc.emit("tetituts://open-transfers", {});
    assert.ok(visible("devices"));
    env.ipc.emit("tetituts://pairing", env.raw.events.event_pairing_result);
    env.ipc.emit("tetituts://open-transfers", {});
    assert.ok(visible("transfer"));
  } finally { shell.stop(); env.state.reset(); }
});

test("indikator kiriman dan pemberitahuan berakhir mengikuti status permintaan", async () => {
  const { env, shell, doc } = await boot();
  try {
    const t = {...env.raw.state.transfers[0], direction: "receive", state: {type: "offered"}};
    const nav = doc.querySelector('[data-nav="transfer"]');
    env.ipc.emit(env.ipc.EVENTS.state, {...env.raw.state, transfers: [t]});
    assert.equal(nav.getAttribute("data-pending"), "1");
    assert.equal(nav.getAttribute("aria-label"), "Sharing, 1 pending transfer");
    env.ipc.emit(env.ipc.EVENTS.state, {...env.raw.state, transfers: []});
    assert.equal(nav.hasAttribute("data-pending"), false);
    assert.equal(doc.querySelector("[data-notice]").textContent, "");
  } finally { shell.stop(); env.state.reset(); }
});

test("Pending shortcuts scroll to the card itself even on Sharing, leaving the decision to the user", async t => {
  const { env, shell, doc, visible } = await boot();
  t.after(() => shell.stop());
  const incoming = { ...env.raw.state.transfers[0], direction: "receive", state: {type: "offered"} };
  env.ipc.emit(env.ipc.EVENTS.state, { ...env.raw.state, transfers: [incoming] });
  const card = doc.querySelector("[data-awaiting]");
  const sidebar = doc.querySelector('[data-nav="transfer"]');
  assert.equal(card.getAttribute("tabindex"), "-1");
  let scrolls = 0;
  card.focus = () => { doc.activeElement = card; };
  card.scrollIntoView = ({block}) => { assert.equal(block, "nearest"); scrolls++; };
  for (const shortcut of [sidebar, sidebar, doc.querySelector("[data-pending-files]")]) {
    doc.activeElement = shortcut;
    shortcut.click();
    assert.ok(visible("transfer"));
    assert.equal(doc.activeElement, card);
  }
  assert.equal(scrolls, 3);
  assert.ok(!env.ipc.calls().some(c => c.cmd === "transfer_answer"));
});

test("pemberitahuan menempatkan fokus pada kiriman yang dimaksud", async () => {
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); };
  const { env, shell, doc } = await boot();
  try {
    const t = {...env.raw.state.transfers[0], direction: "receive", state: {type: "offered"}};
    const second = {...t, offer: "f".repeat(32), label: "Bukti.pdf"};
    env.ipc.emit(env.ipc.EVENTS.state, {...env.raw.state, transfers: [t, second]});
    doc.querySelector('[data-action="notice-open"]').click();
    assert.equal(focused.at(-1).getAttribute("data-fk"), `t:${second.offer}|accept`);
    env.ipc.emit("tetituts://open-transfers", t.offer);
    assert.equal(focused.at(-1).getAttribute("data-fk"), `t:${t.offer}|accept`);
    env.ipc.emit(env.ipc.EVENTS.state, {...env.raw.state, transfers: [second]});
    env.ipc.emit("tetituts://open-transfers", t.offer);
    assert.equal(focused.at(-1).getAttribute("data-panel"), "transfer");
    assert.match(doc.querySelector("[data-notice]").textContent, /no longer pending/);
  } finally { delete Element.prototype.focus; shell.stop(); env.state.reset(); }
});

test("notifikasi kiriman bersih saat membuka Berkas dari sidebar atau sistem", async () => {
  const { env, shell, doc } = await boot();
  try {
    for (const via of ["sidebar", "system"]) {
      doc.querySelector('[data-nav="home"]').click();
      doc.querySelector('[data-view="devices"]').click();
      shell.ctx.notify("View transfer", {panel: "transfer"});
      if (via === "sidebar") doc.querySelector('[data-nav="transfer"]').click();
      else env.ipc.emit("tetituts://open-transfers", null);
      assert.equal(doc.querySelector("[data-notice]").textContent, "");
    }
  } finally { shell.stop(); env.state.reset(); }
});

// ---- audit UI/UX 2 ----
test("menu Izin sistem disembunyikan di luar macOS bila tidak ada izin yang perlu diurus", async () => {
  const { env, shell, doc } = await boot();
  try {
    doc.querySelector('[data-nav="settings"]').click();
    const nav = doc.querySelector('[data-view="onboarding"]');
    shell.ctx.os = "windows";
    const perms = (v) => Object.fromEntries(["post_events", "listen_events", "accessibility", "local_network", "bluetooth", "pasteboard"].map((k) => [k, v]));
    env.ipc.emit(env.ipc.EVENTS.state, { ...env.raw.state, os_permissions: perms("not_applicable") });
    assert.equal(nav.hidden, true);
    env.ipc.emit(env.ipc.EVENTS.state, { ...env.raw.state, os_permissions: { ...perms("not_applicable"), post_events: "not_determined" } });
    assert.equal(nav.hidden, false, "Wayland: izin diminta saat sesi dimulai");
    shell.ctx.os = "macos";
    env.ipc.emit(env.ipc.EVENTS.state, { ...env.raw.state, os_permissions: perms("not_applicable") });
    assert.equal(nav.hidden, false, "macOS selalu menampilkan Izin sistem");
    const mac = { ...env.raw.state, me: { ...env.raw.state.me, controller: false },
      os_permissions: { ...perms("granted"), listen_events: "denied" } };
    env.ipc.emit(env.ipc.EVENTS.state, mac);
    assert.ok(!nav.hasAttribute("data-attention"));
    env.ipc.emit(env.ipc.EVENTS.state, { ...mac, settings: { ...mac.settings, shared_pointer: true } });
    assert.ok(nav.hasAttribute("data-attention"));
  } finally { shell.stop(); env.state.reset(); }
});

test("dismiss_notice hanya menutup pemberitahuan yang dimaksud", async () => {
  const { env, shell, doc } = await boot();
  try {
    const el = doc.querySelector("[data-notice]");
    const a = shell.ctx.notify("Pesan A");
    shell.ctx.dismiss_notice(a);
    assert.equal(el.textContent, "");
    const b = shell.ctx.notify("Pesan B");
    shell.ctx.notify("Pesan C");
    shell.ctx.dismiss_notice(b); // sudah digantikan C: C tetap tampil
    assert.match(el.children.length ? [el.textContent, ...el.children.map((c) => c.textContent)].join(" ") : el.textContent, /Pesan C/);
  } finally { shell.stop(); env.state.reset(); }
});

test("state recovery after subscription and snapshot failures keeps one listener and permits emergency return", async () => {
  const { ipc, state, raw } = await setupFake();
  ipc.useReal();
  const app = await import(pathToFileURL(path.join(UI_DIR, "app.js")).href);
  const doc = createDocument([]);
  const recovery = doc.createElement("div");
  recovery.setAttribute("data-state-recovery", "");
  const retry = doc.createElement("button");
  retry.setAttribute("data-retry-state", "");
  doc.appendChild(recovery).appendChild(retry);
  const events = new Map();
  const sent = [];
  let attempts = 0;
  let snapshots = 0;
  globalThis.__TAURI__ = {
    event: { async listen(name, fn) {
      if (name === ipc.EVENTS.state && ++attempts === 1) throw new Error("subscription failed");
      assert.ok(!events.has(name));
      events.set(name, fn);
      return () => events.delete(name);
    } },
    core: { async invoke(cmd) {
      if (cmd === "app_state" && ++snapshots === 1) throw new Error("snapshot failed");
      sent.push(cmd);
      return raw.state;
    } },
  };
  let shell;
  try {
    shell = await app.start(doc);
    assert.equal(recovery.hidden, false);
    await assert.rejects(shell.ctx.ipc.invoke("files_send"), /Retry/);
    await shell.ctx.ipc.invoke("focus_set", {target: {type: "local"}});
    assert.deepEqual(sent, ["focus_set"]);
    retry.click(); retry.click();
    await new Promise(setImmediate);
    assert.equal(snapshots, 1);
    assert.equal(recovery.hidden, false);
    retry.click();
    await new Promise(setImmediate);
    assert.equal(recovery.hidden, true);
    await shell.ctx.ipc.invoke("files_send");
    assert.equal(attempts, 3);
    shell.stop();
    shell = null;
    assert.equal(events.size, 0);
  } finally { shell?.stop(); delete globalThis.__TAURI__; ipc.useReal(); state.reset(); }
});

test("a stalled startup read exposes Retry and a late response cannot replace the retry result", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { ipc, raw, state } = await setupFake();
  const { start } = await import(pathToFileURL(path.join(UI_DIR, "app.js")).href);
  let finish;
  const doc = createDocument([]);
  const recovery = doc.createElement("div");
  recovery.hidden = true;
  recovery.setAttribute("data-state-recovery", "");
  const retry = doc.createElement("button");
  retry.setAttribute("data-retry-state", "");
  doc.appendChild(recovery).appendChild(retry);
  ipc.useFake({ handlers: { app_state: () => finish ? raw.state : new Promise(resolve => { finish = resolve; }) } });
  const loading = start(doc);
  await new Promise(setImmediate);
  assert.equal(typeof finish, "function");
  t.mock.timers.tick(10000);
  await new Promise(setImmediate);
  assert.equal(recovery.hidden, false);
  assert.equal(retry.disabled, false);
  const shell = await loading;
  t.after(() => shell.stop());
  await assert.rejects(shell.ctx.ipc.invoke("clipboard_send"), /Retry/);
  retry.click();
  await new Promise(setImmediate);
  assert.ok(recovery.hidden);
  finish({ ...raw.state, peers: [] });
  await new Promise(setImmediate);
  assert.equal(state.get().peers.length, raw.state.peers.length);
});

test("a stalled subscription can be retried without leaking the late listener", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { ipc, raw, state } = await setupFake();
  ipc.useReal();
  let finish, late, removed = 0, failures = 0;
  globalThis.__TAURI__ = {
    event: { listen(_name, fn) {
      if (late) return Promise.resolve(() => {});
      late = fn;
      return new Promise(resolve => { finish = resolve; });
    } },
    core: { invoke: () => raw.state },
  };
  t.after(() => { state.reset(); delete globalThis.__TAURI__; });
  const first = state.start(() => failures++);
  t.mock.timers.tick(10000);
  await new Promise(setImmediate);
  assert.equal(failures, 1);
  await first;
  await state.start();
  finish(() => removed++);
  await new Promise(setImmediate);
  late({ payload: { ...raw.state, peers: [] } });
  assert.equal(removed, 1);
  assert.equal(state.get().peers.length, raw.state.peers.length);
});

test("late bind notice stays quiet after the actual listener matches saved settings", async () => {
  const { env, shell, doc } = await boot(["devices", "settings"]);
  const notice = doc.querySelector("[data-notice]");
  const {state: raw} = env.raw;
  const busy = {...raw, settings: {...raw.settings, listening: true, port: 25999}};
  const failed = {code: "listen_gagal", message: "Requested port is busy."};
  try {
    env.ipc.emit(env.ipc.EVENTS.notice, failed);
    assert.ok(!notice.textContent);
    env.ipc.emit(env.ipc.EVENTS.state, busy);
    assert.match(doc.querySelector('[data-role="listener"]').textContent, /Requested port is busy/);
    env.ipc.emit(env.ipc.EVENTS.notice, failed);
    assert.equal(notice.textContent, failed.message);
    env.ipc.emit(env.ipc.EVENTS.state, {...busy, me: {...raw.me, listening: true, port: 25999}});
    assert.equal(notice.textContent, "");
    env.ipc.emit(env.ipc.EVENTS.notice, failed);
    assert.equal(notice.textContent, "");
    assert.equal(doc.querySelector('[data-role="listener"]').textContent, "Listening on port 25999.");
  } finally { shell.stop(); }
});

test("compact panel picker, pending conflicts and pairing modal share navigation state", async () => {
  const { env, shell, doc, visible } = await boot();
  try {
    const picker = doc.querySelector("[data-panel-picker]");
    const pending = doc.querySelector("[data-pending-files]");
    assert.equal(picker.getAttribute("aria-label"), "Current panel");
    assert.equal(picker.children.length, 4);
    for (const name of ["home", "transfer", "broadcast", "settings"]) {
      picker.value = name;
      picker.dispatch("change");
      assert.ok(visible(name));
      assert.equal(doc.querySelector(`[data-nav="${name}"]`).getAttribute("aria-current"), "page");
    }
    const t = { ...env.raw.state.transfers[0], direction: "receive", state: { type: "conflict", entries: [0] } };
    env.ipc.emit(env.ipc.EVENTS.state, { ...env.raw.state, transfers: [t] });
    assert.ok(!pending.hidden);
    assert.equal(pending.getAttribute("aria-label"), "View 1 pending transfer");
    assert.equal(picker.querySelector('[value="transfer"]').textContent, "Sharing, 1 pending transfer");
    pending.click();
    assert.ok(visible("transfer"));
    assert.equal(picker.value, "transfer");
    env.ipc.emit(env.ipc.EVENTS.pairing, env.raw.events.event_pairing_prompt);
    picker.value = "settings";
    picker.dispatch("change");
    assert.equal(picker.value, "home");
    assert.ok(visible("devices"));
    env.ipc.emit(env.ipc.EVENTS.state, { ...env.raw.state, transfers: [] });
    assert.ok(pending.hidden);
  } finally { shell.stop(); }
});

test("session summary follows pointer, recipient, controller and Broadcast across panels", async () => {
  const { env, shell, doc } = await boot();
  try {
    const session = doc.querySelector("[data-session]");
    const summary = () => session.querySelector("strong").textContent;
    const send = s => env.ipc.emit(env.ipc.EVENTS.state, { ...env.raw.state, controlled_by: null, pointer_on: null, ...s });
    const peers = env.raw.state.peers.map(p => ({ ...p, name: "Office" }));
    const peer = peers[0].id;
    const focus = { mode: "remote", peer };
    send({ peers, focus });
    shell.show("settings");
    assert.match(summary(), /Controlling Office · ID /);
    assert.ok(!session.hidden);
    const button = session.querySelector("button");
    button.click();
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(env.ipc.calls().at(-1), { cmd: "focus_set", args: { target: { type: "local" } } });
    send({ peers, focus, pointer_on: peer });
    assert.match(summary(), /Pointer is on Office/);
    assert.equal(button.textContent, "Bring pointer here");
    send({ peers, controlled_by: { peer } });
    assert.match(summary(), /Controlled by Office/);
    assert.equal(button.textContent, "Take back control");
    send({ focus: { mode: "broadcast", members: [peer] } });
    assert.equal(summary(), "Broadcasting to 1 device");
    send({ focus: { mode: "local" }, clipboard: { status: "unconfirmed" } });
    assert.ok(session.hidden);
    assert.match(doc.querySelector("[data-clip-status]").textContent, /not confirmed.*before sending again/);
  } finally { shell.stop(); }
});
