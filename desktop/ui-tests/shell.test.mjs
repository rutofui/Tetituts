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

test("each panel continues the workspace heading outline without skipping levels", async t => {
  for (const name of PANELS) {
    const m = await mountPanel(name);
    t.after(() => m.panel.unmount());
    m.panel.update(m.raw.state);
    const headings = [];
    function collect(node) {
      if (node.hidden) return;
      if (/^H[1-6]$/.test(node.tagName)) headings.push(node);
      for (const child of node.children) collect(child);
    }
    collect(m.root);
    assert.ok(headings.length, name);
    let level = 1;
    for (const heading of headings) {
      const next = Number(heading.tagName.slice(1));
      assert.ok(next > 1 && next <= level + 1, `${name}: h${level} to h${next} at ${heading.textContent}`);
      level = next;
    }
  }
});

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

test("hanya lib/native-ipc.js menyentuh __TAURI__; tidak ada import keluar desktop/ui/", () => {
  for (const f of walk(UI_DIR)) {
    if (!/\.(js|mjs|html|css)$/.test(f)) continue;
    const text = fs.readFileSync(f, "utf8");
    const rel = path.relative(UI_DIR, f);
    if (rel !== path.join("lib", "native-ipc.js") && !/^identify\./.test(rel)) {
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
  for (const extra of [{ altKey: true }, { isComposing: true }, { keyCode: 229 }, { defaultPrevented: true }]) {
    assert.ok(!move("ArrowRight", extra));
    assert.equal(doc.activeElement, nav("settings"));
  }
  assert.ok(!move("Tab"));
  doc.activeElement.click();
  assert.ok(visible("settings"));
  view("settings").focus();
  view("onboarding").hidden = true;
  move("ArrowRight");
  assert.equal(doc.activeElement, view("settings/input"));
  move("ArrowRight");
  assert.equal(doc.activeElement, view("settings/network"), "the hidden permissions tab is skipped");
  nav("home").click();
  view("home").focus();
  view("devices").hidden = true;
  move("ArrowRight");
  assert.equal(doc.activeElement, view("layout"));
  move("Home");
  assert.equal(doc.activeElement, view("home"));
  move("End");
  assert.equal(doc.activeElement, view("connect"));
  assert.ok(visible("home"));
});

test("Menu shortcuts open each menu, are named on it and give way to everything else", async t => {
  const { env, shell, doc, visible } = await boot(undefined, { noTransfers: true });
  t.after(() => shell.stop());
  for (const b of doc.querySelectorAll("[data-nav]")) b.focus = () => { doc.activeElement = b; };
  const nav = name => doc.querySelector(`[data-nav="${name}"]`);
  const mac = shell.ctx.os === "macos";
  const mod = mac ? { metaKey: true } : { ctrlKey: true };
  const press = (event) => {
    let handled = false;
    doc.dispatch("keydown", { isTrusted: true, ...event, preventDefault() { handled = true; } });
    return handled;
  };
  const menus = ["home", "transfer", "broadcast", "settings"];
  for (const [i, name] of [...menus.entries()].reverse()) {
    const label = `${mac ? "Cmd" : "Ctrl"} + ${i + 1}`;
    assert.ok(nav(name).getAttribute("data-tooltip").startsWith(label));
    assert.ok(nav(name).getAttribute("aria-keyshortcuts").startsWith(`${mac ? "Meta" : "Control"}+${i + 1}`));
    assert.ok(press({ ...mod, code: `Digit${i + 1}`, key: String(i + 1) }));
    assert.ok(visible(name), name);
    assert.ok(doc.activeElement === nav(name), "focus leaves the panel that was hidden");
  }
  assert.ok(press({ ...mod, code: "Comma", key: "," }));
  assert.ok(visible("settings"));
  assert.match(nav("settings").getAttribute("data-tooltip"), / or (?:Ctrl|Cmd) \+ ,$/);

  const home = { code: "Digit1", key: "1" };
  for (const [why, event] of [
    ["no modifier", home], ["the other modifier", { ...home, ...(mac ? { ctrlKey: true } : { metaKey: true }) }],
    ["AltGr", { ...home, ctrlKey: true, altKey: true }], ["Shift", { ...home, ...mod, shiftKey: true }],
    ["an input method", { ...home, ...mod, isComposing: true }], ["an input method in WebKit", { ...home, ...mod, keyCode: 229 }],
    ["a held key", { ...home, ...mod, repeat: true }], ["a handled key", { ...home, ...mod, defaultPrevented: true }],
    ["another digit", { ...mod, code: "Digit5", key: "5" }],
  ]) {
    assert.ok(!press(event), why);
    assert.ok(visible("settings"), why);
  }
  // An older version could save this as the return shortcut. That one wins.
  const settings = { ...env.raw.state.settings, chord: { ctrl: !mac, alt: false, shift: false, meta: mac, key: "Digit1" } };
  env.ipc.emit(env.ipc.EVENTS.state, { ...env.raw.state, transfers: [], settings });
  assert.ok(!press({ ...home, ...mod }));
  env.ipc.emit(env.ipc.EVENTS.state, { ...env.raw.state, transfers: [] });
  doc.querySelector("[data-sidebar]").setAttribute("inert", "");
  assert.ok(!press({ ...home, ...mod }), "the menus are blocked during a restart");
  doc.querySelector("[data-sidebar]").removeAttribute("inert");
  // The pairing dialog keeps its question on screen.
  env.ipc.emit(env.ipc.EVENTS.pairing, env.raw.events.event_pairing_prompt);
  assert.ok(visible("devices"));
  const focused = doc.activeElement;
  press({ ...mod, code: "Digit2", key: "2" });
  assert.ok(visible("devices") && doc.activeElement === focused);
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
  const main = doc.querySelector("body").appendChild(doc.createElement("main"));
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
  assert.ok(main.contains(tip));
  assert.ok(main.contains(doc.querySelector("[data-toast]")));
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

test("Keyboard tooltip survives focus scrolling only while its target is visible", async t => {
  const { mountFeedback } = await lib("feedback");
  const doc = createDocument();
  doc.defaultView = { innerWidth: 260, innerHeight: 280 };
  const main = doc.querySelector("body").appendChild(doc.createElement("main"));
  main.getBoundingClientRect = () => ({ top: 90, bottom: 280, left: 0, right: 260 });
  const card = main.appendChild(doc.createElement("button"));
  card.setAttribute("data-tooltip", "Monitor 1");
  card.getClientRects = () => [{}];
  let top = 142;
  card.getBoundingClientRect = () => ({ left: 15, right: 75, top, bottom: top + 40, width: 60 });
  card.matches = selector => selector === ":focus-visible";
  doc.activeElement = card;
  const feedback = mountFeedback(doc);
  t.after(() => feedback.stop());
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const tip = main.querySelector('[role="tooltip"]');
  tip.offsetWidth = 90;
  tip.offsetHeight = 35;
  doc.dispatch("focusin", { target: card });
  doc.dispatch("scroll", { target: main });
  t.mock.timers.tick(150);
  assert.equal(tip.textContent, "Monitor 1");
  doc.dispatch("scroll", { target: main });
  assert.ok(tip.hidden);
  doc.dispatch("focusin", { target: card });
  top = 30;
  doc.dispatch("scroll", { target: main });
  t.mock.timers.tick(150);
  assert.ok(tip.hidden);
  assert.ok(!card.hasAttribute("aria-describedby"));
  doc.activeElement = null;
  top = 142;
  doc.dispatch("pointerover", { target: card });
  doc.dispatch("scroll", { target: main });
  t.mock.timers.tick(500);
  assert.ok(tip.hidden);
});

test("A tooltip stays tied to an available control and releases only its description", async t => {
  const { mountFeedback } = await lib("feedback");
  const doc = createDocument();
  doc.body = doc.querySelector("body");
  const main = doc.body.appendChild(doc.createElement("main"));
  const section = main.appendChild(doc.createElement("section"));
  const target = section.appendChild(doc.createElement("button"));
  target.setAttribute("data-tooltip", "Change position");
  target.setAttribute("aria-describedby", "warning");
  target.getClientRects = () => [{}];
  target.getBoundingClientRect = () => ({ left: 8, top: 16, bottom: 44, width: 80 });
  target.matches = () => true;
  let observer;
  doc.defaultView = {
    innerWidth: 320, innerHeight: 360,
    MutationObserver: class {
      constructor(fn) { this.fn = fn; }
      observe(node, opts) { observer = { node, opts, notify: this.fn }; }
      disconnect() { observer = null; }
    },
  };
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const feedback = mountFeedback(doc);
  t.after(() => feedback.stop());
  const tip = doc.querySelector('[role="tooltip"]');
  tip.offsetWidth = 105;
  tip.offsetHeight = 35;
  for (const state of ["inert", "hidden"]) {
    doc.dispatch("focusin", { target });
    section.setAttribute(state, "");
    t.mock.timers.tick(150);
    assert.ok(tip.hidden);
    assert.equal(target.getAttribute("aria-describedby"), "warning");
    section.removeAttribute(state);
    doc.dispatch("pointerover", { target });
    t.mock.timers.tick(460);
    assert.equal(tip.hidden, false);
    assert.equal(target.getAttribute("aria-describedby"), "warning shell-tooltip");
    assert.ok(observer.opts.attributeFilter.includes(state));
    target.setAttribute("aria-describedby", "warning shell-tooltip position");
    section.setAttribute(state, "");
    observer.notify();
    assert.ok(tip.hidden);
    assert.equal(observer, null);
    assert.equal(target.getAttribute("aria-describedby"), "warning position");
    target.setAttribute("aria-describedby", "warning");
    section.removeAttribute(state);
  }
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

async function pairingWorkspace(t, registration, options = {}) {
  const env = await setupFake();
  env.ipc.useReal();
  const app = await import("../ui/app.js");
  const peer = env.raw.events.event_pairing_prompt;
  const state = { ...env.raw.state, transfers: [],
    pairing: { open_until: Date.now() + 55000, attempts_left: 3, ...options.pairing } };
  if (options.peers) state.peers = options.peers;
  if (options.firstUse) state.peers = [];
  const active = new Set();
  let stateListener;
  const calls = [];
  let registrations = 0;
  const doc = createDocument(["home", "devices", "connect"]);
  Element.prototype.focus = function () { doc.activeElement = this; };
  globalThis.__TAURI__ = {
    core: { invoke: async (cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "app_state") return options.readState ? options.readState(state) : state;
      if (options.commands?.[cmd]) return options.commands[cmd](args, emit, peer);
      if (cmd === "pair_with") return { attempt: peer.attempt };
      return env.fake.handlers[cmd]?.(args);
    } },
    event: { listen: async (event, fn) => {
      if (event === env.ipc.EVENTS.state) {
        stateListener = fn;
        return () => { stateListener = undefined; };
      }
      if (event !== env.ipc.EVENTS.pairing) return () => {};
      await registration?.(++registrations, payload => fn({ payload }), peer);
      active.add(fn);
      return () => active.delete(fn);
    } },
  };
  let shell;
  t.after(() => {
    shell?.stop();
    delete Element.prototype.focus;
    delete globalThis.__TAURI__;
    env.ipc.useReal();
    env.state.reset();
  });
  shell = await app.start(doc);
  await new Promise(setImmediate);
  const devices = doc.querySelector('[data-panel="devices"]');
  function emit(payload = peer) {
    for (const fn of [...active]) fn({ payload });
  }
  const snapshot = pairing => stateListener({ payload: { ...state, pairing } });
  return { peer, devices, shell, doc, active, emit, snapshot, calls };
}

function visiblePairingText(root) {
  return root.hidden ? "" : [root.textContent, ...root.children.map(visiblePairingText)].join(" ");
}

test("an incomplete prompt cannot suppress recovery or an explicit close", async t => {
  const { devices, calls, emit, peer, doc } = await pairingWorkspace(t, (_, send, prompt) =>
    send({ ...prompt, code: "" }), {
    pairing: { awaiting_decision: true }, commands: {
      pairing_refresh(_, deliver, prompt) { deliver({ ...prompt, fingerprint: "" }); },
    },
  });
  assert.equal(calls.filter(c => c.cmd === "pairing_refresh").length, 1);
  assert.equal(!!devices.querySelector('[role="dialog"]'), false);
  assert.ok(doc.querySelector('[data-panel="connect"]').querySelector('[data-action="pairing-close"]'));
  emit(peer);
  assert.ok(devices.querySelector('[role="dialog"]'));
  assert.equal(calls.filter(c => c.cmd === "pairing_confirm").length, 0);
});

test("shutting down while the pairing listener starts cannot fetch a comparison", async t => {
  let ready;
  const gate = new Promise(resolve => { ready = resolve; });
  const { shell, calls, active, devices } = await pairingWorkspace(t, () => gate, {
    pairing: { awaiting_decision: true },
  });
  shell.stop();
  ready();
  await new Promise(setImmediate);
  assert.equal(active.size, 0);
  assert.equal(!!devices.querySelector('[role="dialog"]'), false);
  assert.ok(!calls.some(c => /^(pairing_|pair_with)/.test(c.cmd)));
});

test("a missing outgoing comparison cannot close a separate receiving window", async t => {
  const { doc, shell, calls } = await pairingWorkspace(t, null, {
    firstUse: true,
    pairing: { awaiting_decision: true, outgoing_review: { attempt: 4, until: Date.now() + 55000 } },
    commands: { pairing_refresh() {} },
  });
  for (const [panel, link] of [["home", "pairing-active"], ["devices", "add-device"]]) {
    assert.ok(shell.show(panel));
    const root = doc.querySelector(`[data-panel="${panel}"]`);
    assert.ok(!root.querySelector('[data-action="pairing-close"]'), panel);
    const review = root.querySelector(`[data-action="${link}"]`);
    assert.ok(!review.closest("[hidden]"), panel);
    assert.match(review.textContent, /Review/, panel);
    review.click();
    const connect = doc.querySelector('[data-panel="connect"]');
    assert.ok(!connect.hidden, panel);
    assert.ok(connect.querySelector('[data-action="pairing-close"]').closest("[hidden]"));
    assert.match(visiblePairingText(connect), /code is unavailable.*Reopen/i, panel);
  }
  assert.ok(!calls.some(c => ["pairing_open", "pairing_close", "pairing_confirm"].includes(c.cmd)));
});

for (const [panel, link] of [["home", "pairing-active"], ["devices", "add-device"], ["connect"]]) {
  test("a paired workspace can retrieve a missing outgoing code from " + panel, async t => {
    let release;
    const delay = new Promise(resolve => { release = resolve; });
    let reads = 0;
    const { shell, doc, calls, devices } = await pairingWorkspace(t, null, {
      pairing: { awaiting_decision: true, outgoing_review: { attempt: 51, until: Date.now() + 60000 } },
      commands: { async pairing_refresh(_, emit, prompt) {
        if (++reads === 1) return;
        await delay;
        emit({ ...prompt, initiator: true, attempt: 51 });
      } },
    });
    assert.equal(reads, 1);
    assert.ok(shell.show(panel));
    if (link) doc.querySelector(`[data-panel="${panel}"]`).querySelector(`[data-action="${link}"]`).click();
    const root = doc.querySelector('[data-panel="connect"]');
    assert.ok(!root.hidden);
    assert.match(visiblePairingText(root), /code is unavailable/i);
    const close = root.querySelector('[data-action="pairing-close"]');
    assert.ok(!close || close.closest("[hidden]"));
    const retry = root.querySelector('[data-action="pairing-retry"]');
    assert.ok(retry && !retry.closest("[hidden]"));
    retry.focus();
    retry.click();
    retry.click();
    assert.equal(retry.getAttribute("aria-busy"), "true");
    assert.equal(doc.activeElement, retry);
    assert.equal(reads, 2);
    release();
    await new Promise(setImmediate);
    const dialog = devices.querySelector('[role="dialog"]');
    assert.ok(dialog && doc.activeElement === dialog && !devices.hidden);
    assert.equal(dialog.getAttribute("data-attempt"), "51");
    assert.ok(!calls.some(c => ["pairing_close", "pairing_confirm", "pairing_open", "pair_with"].includes(c.cmd)));
  });
}

// Step 1 compares the code. The access choices follow once it matches.
const matched = devices => { devices.querySelector('[data-action="pair-match"]')?.click(); return devices; };
const approve = devices => {
  const accept = matched(devices).querySelector('[data-action="pair-accept"]');
  (accept.getAttribute("aria-disabled") === "true" ? devices.querySelector('[data-action="pair-none"]') : accept).click();
};
const filesRequested = devices => /requested/.test(matched(devices)
  .querySelector('[data-preset="files"]')?.getAttribute("aria-label") ?? "");
const canDecide = devices => !matched(devices).querySelector('[data-action="pair-accept"]').disabled;

function liveComparison(attempt, incoming, waiting = false) {
  const review = { attempt, until: Date.now() + 110000 };
  return incoming ? { incoming_attempt: attempt, ...(!waiting && { incoming_review: review }) }
    : { outgoing_review: review };
}

function deliverComparison(send, peer, attempt, incoming, waiting = false) {
  send({ ...peer, attempt, initiator: !incoming, supports_requests: true, fingerprint: "b".repeat(64) });
  if (incoming && !waiting) send({ type: "pairing_review", attempt, request: { files: true } });
}

for (const incoming of [true, false]) {
  for (const outcome of ["accept", "decline", "expired"]) {
    test("crossed comparisons restore the remaining code after " + outcome + ", newest incoming " + incoming, async t => {
      let reads = 0, release;
      const pending = new Promise(resolve => { release = resolve; });
      const older = { awaiting_decision: true, ...liveComparison(11, !incoming) };
      const both = { ...older, ...liveComparison(12, incoming) };
      const { devices, calls, emit, snapshot } = await pairingWorkspace(t, null, {
        pairing: both, commands: {
          pairing_confirm: () => pending,
          pairing_refresh(_, send, peer) {
            const first = ++reads === 1;
            deliverComparison(send, peer, first ? 12 : 11, first ? incoming : !incoming);
          },
        },
      });
      const dialog = () => devices.querySelector('[role="dialog"]');
      assert.equal(dialog()?.getAttribute("data-attempt"), "12");
      snapshot(both);
      assert.equal(reads, 1);
      if (outcome !== "expired") {
        if (outcome === "accept") approve(devices);
        else dialog().querySelector('[data-action="pair-reject"]').click();
      }
      emit({ type: "pairing_result", attempt: 12, ok: outcome === "accept",
        why: outcome === "expired" ? "expired" : "rejected", peer: "b".repeat(64) });
      snapshot(older);
      snapshot(older);
      release();
      await new Promise(setImmediate);
      assert.equal(reads, 2);
      assert.equal(dialog()?.getAttribute("data-attempt"), "11");
      assert.ok(canDecide(devices));
      assert.deepEqual(calls.filter(c => c.cmd === "pairing_confirm").map(c => [c.args.attempt, c.args.accept]),
        outcome === "expired" ? [] : [[12, outcome === "accept"]]);
    });
  }
}

for (const first of ["delivered", "recovered", "missed"]) {
  for (const second of ["incoming", "outgoing", "unknown"]) {
    test("a second missing prompt is recovered only once " + first + " " + second, async t => {
      let reads = 0, next = false;
      const registration = first === "delivered" ? (_, send, prompt) => deliverComparison(send, prompt, 31, true) : null;
      const { devices, calls, snapshot, emit } = await pairingWorkspace(t, registration, {
        pairing: { awaiting_decision: true, ...liveComparison(31, true) },
        commands: { pairing_refresh(_, send, peer) {
          reads++;
          if (next) deliverComparison(send, peer, 32, second !== "outgoing", second === "unknown");
          else if (first === "recovered") deliverComparison(send, peer, 31, true);
        } },
      });
      const initial = first === "delivered" ? 0 : 1;
      assert.equal(reads, initial);
      emit({ type: "pairing_result", attempt: 31, ok: false, why: "expired" });
      snapshot({ awaiting_decision: false });
      next = true;
      const view = { awaiting_decision: true, ...(second !== "unknown" && liveComparison(32, second === "incoming")) };
      for (let i = 0; i < 6; i++) snapshot(view);
      await new Promise(setImmediate);
      assert.equal(reads, initial + 1);
      assert.equal(devices.querySelector('[role="dialog"]')?.getAttribute("data-attempt"), "32");
      assert.ok(!calls.some(c => /^(pairing_confirm|pairing_open|pairing_close|pair_with)$/.test(c.cmd)));
    });
  }
}

// A receiving window and an outgoing request can be live together.
// Only the user may decline either of these comparisons.
for (const incoming of [true, false]) {
  for (const order of ["earlier first", "newer first", "startup", "snapshot first"]) {
    test("live crossed prompts keep both requests " + order + " incoming " + incoming, async t => {
      const older = { awaiting_decision: true, ...liveComparison(41, !incoming) };
      const both = { ...older, ...liveComparison(42, incoming) };
      let remaining = false;
      const startup = order === "startup" ? (_, send, prompt) => deliverComparison(send, prompt, 41, !incoming) : null;
      const { emit, peer, devices, calls, snapshot, doc } = await pairingWorkspace(t, startup, {
        pairing: startup || order === "snapshot first" ? both : {},
        commands: {
          pairing_refresh(_, send, prompt) {
            deliverComparison(send, prompt, remaining ? 41 : 42, remaining ? !incoming : incoming);
          },
        },
      });
      const dialog = () => devices.querySelector('[role="dialog"]');
      const answers = () => calls.filter(c => c.cmd === "pairing_confirm").map(c => [c.args.attempt, c.args.accept]);
      if (order === "earlier first") {
        deliverComparison(emit, peer, 41, !incoming);
        const old = dialog().querySelector('[data-action="pair-reject"]');
        deliverComparison(emit, peer, 42, incoming);
        old.click();
        assert.equal(dialog().querySelector('[data-action="pair-match"]').getAttribute("aria-disabled"), "true");
        dialog().querySelector('[data-action="pair-match"]').click();
        assert.ok(!dialog().querySelector('[data-action="pair-accept"]'));
      } else if (!startup) {
        deliverComparison(emit, peer, 42, incoming);
        deliverComparison(emit, peer, 41, !incoming);
      }
      assert.deepEqual(answers(), []);
      assert.equal(dialog()?.getAttribute("data-attempt"), "42");
      const choice = dialog().querySelector('[data-action="pair-reject"]');
      choice.focus();
      snapshot(both);
      deliverComparison(emit, peer, 41, !incoming);
      snapshot(both);
      await new Promise(setImmediate);
      assert.equal(dialog()?.getAttribute("data-attempt"), "42");
      assert.ok(doc.activeElement === choice);
      // A code that replaced another one is held for a moment.
      const held = dialog().querySelector('[data-action="pair-match"]').hasAttribute("aria-disabled");
      if (incoming && !held) assert.ok(filesRequested(devices));
      assert.deepEqual(answers(), []);
      dialog().querySelector('[data-action="pair-reject"]').click();
      remaining = true;
      emit({ type: "pairing_result", attempt: 42, ok: false, why: "rejected" });
      snapshot(older);
      snapshot(older);
      await new Promise(setImmediate);
      assert.equal(dialog()?.getAttribute("data-attempt"), "41");
      assert.deepEqual(answers(), [[42, false]]);
      if (!incoming) assert.ok(filesRequested(devices));
      assert.equal(calls.filter(c => c.cmd === "pairing_refresh").length,
        startup || order === "snapshot first" ? 2 : 1);
    });
  }
}

for (const preferred of [1, 2, 3, "1", null]) {
  test("crossed device preference must identify an active comparison " + preferred, async t => {
    const target = preferred === 1 ? 1 : 2;
    const both = { awaiting_decision: true, preferred_attempt: preferred,
      ...liveComparison(1, false), ...liveComparison(2, true, true) };
    const { devices, calls, emit, peer, snapshot, doc } = await pairingWorkspace(t, (_, send, prompt) =>
      deliverComparison(send, prompt, 2, true, true), {
      pairing: both,
      commands: { pairing_refresh(_, send, prompt) { deliverComparison(send, prompt, target, target === 2, true); } },
    });
    const dialog = () => devices.querySelector('[role="dialog"]');
    assert.equal(dialog()?.getAttribute("data-attempt"), String(target));
    const choice = dialog().querySelector('[data-action="pair-reject"]');
    choice.focus();
    for (let i = 0; i < 3; i++) {
      snapshot(both);
      deliverComparison(emit, peer, 3 - target, target === 1, true);
    }
    assert.ok(doc.activeElement === choice);
    assert.equal(dialog()?.getAttribute("data-attempt"), String(target));
    if (target === 2) assert.ok(!canDecide(devices));
    else assert.equal(dialog().getAttribute("data-step"), "code");
    assert.equal(calls.filter(c => c.cmd === "pairing_refresh").length, target === 1 ? 1 : 0);
    assert.ok(!calls.some(c => c.cmd === "pairing_confirm"));
  });
}

for (const incoming of [false, true]) {
  test("missing crossed code leaves recovery reachable " + incoming, async t => {
    const first = { awaiting_decision: true, ...liveComparison(31, !incoming) };
    const both = { ...first, ...liveComparison(32, incoming) };
    let reads = 0;
    const { devices, calls, snapshot, shell, doc } = await pairingWorkspace(t, (_, send, peer) =>
      deliverComparison(send, peer, 31, !incoming), {
      pairing: first,
      commands: { pairing_refresh(_, send, peer) {
        if (++reads === 2) deliverComparison(send, peer, 32, incoming);
      } },
    });
    const dialog = () => devices.querySelector('[role="dialog"]');
    assert.equal(dialog()?.getAttribute("data-attempt"), "31");
    snapshot(both);
    snapshot(both);
    await new Promise(setImmediate);
    assert.equal(reads, 1);
    assert.ok(!dialog());
    checkPairReload(doc, shell).click();
    await new Promise(setImmediate);
    assert.equal(reads, 2);
    assert.equal(dialog()?.getAttribute("data-attempt"), "32");
    assert.ok(!calls.some(c => c.cmd === "pairing_confirm"));
  });

  test("a missing result cannot leave an observed comparison on screen " + incoming, async t => {
    const { devices, calls, snapshot, shell, emit, peer } = await pairingWorkspace(t);
    const dialog = () => devices.querySelector('[role="dialog"]');
    deliverComparison(emit, peer, 82, incoming);
    snapshot({ awaiting_decision: false }); // Older than the prompt.
    assert.equal(dialog()?.getAttribute("data-attempt"), "82");
    snapshot({ awaiting_decision: true, ...liveComparison(82, incoming) });
    snapshot({ open_until: null, attempts_left: 0, closed_reason: "expired" });
    await new Promise(setImmediate);
    assert.ok(!dialog());
    assert.ok(shell.show("connect", true));
    deliverComparison(emit, peer, 82, incoming);
    assert.ok(!dialog());
    assert.ok(devices.hidden);
    assert.ok(!calls.some(c => c.cmd === "pairing_confirm" || c.cmd === "pairing_refresh"));
  });
}

for (const failure of ["rejected", "no reply"]) {
  for (const lost of ["before", "after"]) {
    test("unavailable comparison panel can recover " + failure + " " + lost, async t => {
      const state = { awaiting_decision: true, ...liveComparison(61, true, true) };
      let retry = false;
      const { devices, calls, snapshot, shell, emit, peer, doc } = await pairingWorkspace(t, null, {
        commands: {
          pairing_confirm() {
            if (failure === "rejected") throw new Error("private IPC details");
            return new Promise(() => {});
          },
          pairing_refresh(_, send, prompt) { if (retry) deliverComparison(send, prompt, 61, true, true); },
        },
      });
      if (lost === "before") shell.mounted.devices.unmount();
      deliverComparison(emit, peer, 61, true, true);
      if (lost === "after") {
        snapshot(state);
        shell.mounted.devices.unmount();
      }
      deliverComparison(emit, peer, 61, true, true);
      snapshot(state);
      snapshot(state);
      await new Promise(setImmediate);
      assert.ok(shell.show("connect", true));
      const network = doc.querySelector('[data-panel="connect"]');
      const close = network.querySelector('[data-action="pairing-close"]');
      assert.ok(close && !close.closest("[hidden]"));
      assert.ok(!visiblePairingText(network).includes("private IPC details"));
      const view = await import("../ui/panels/devices.js");
      shell.mounted.devices = view.mount(devices, shell.ctx);
      snapshot(state);
      snapshot(state);
      await new Promise(setImmediate);
      const reload = checkPairReload(doc, shell);
      retry = true;
      reload.click();
      await new Promise(setImmediate);
      const dialog = () => devices.querySelector('[role="dialog"]');
      assert.equal(dialog()?.getAttribute("data-attempt"), "61");
      assert.ok(!canDecide(devices));
      emit({ type: "pairing_result", attempt: 61, ok: false, why: "rejected" });
      snapshot({ awaiting_decision: false });
      deliverComparison(emit, peer, 61, true, true);
      assert.ok(!dialog());
      assert.deepEqual(calls.filter(c => c.cmd === "pairing_confirm").map(c => [c.args.attempt, c.args.accept]), [[61, false]]);
    });
  }
}

test("an observed outgoing request unlocks Pair when the terminal event was lost", async t => {
  let release;
  const { devices, doc, shell, calls, snapshot, emit, peer } = await pairingWorkspace(t, null, {
    commands: { pair_with: () => new Promise(done => { release = done; }) },
  });
  shell.show("connect", true);
  const manual = doc.querySelector('[data-panel="connect"]').querySelector('[data-section="manual"]');
  manual.querySelector('[data-field="host"]').value = "192.168.1.20";
  const pair = manual.querySelector('[data-action="pair"]');
  pair.click();
  await new Promise(setImmediate);
  deliverComparison(emit, peer, 88, false);
  snapshot({ awaiting_decision: true, ...liveComparison(88, false) });
  assert.equal(pair.getAttribute("aria-disabled"), "true");
  snapshot({ awaiting_decision: false });
  release({ attempt: 88 });
  await new Promise(setImmediate);
  assert.ok(!devices.querySelector('[role="dialog"]'));
  assert.ok(shell.show("connect", true));
  assert.ok(!pair.hasAttribute("aria-disabled"));
  assert.ok(!calls.some(c => c.cmd === "pairing_confirm"));
  assert.equal(calls.filter(c => c.cmd === "pair_with").length, 1);
});

test("a confirmed outgoing request keeps its real result after the local decision disappears", async t => {
  const { devices, calls, snapshot, emit, peer } = await pairingWorkspace(t);
  deliverComparison(emit, peer, 70, false);
  snapshot({ awaiting_decision: true, ...liveComparison(70, false) });
  approve(devices);
  snapshot({ awaiting_decision: false });
  await new Promise(setImmediate);
  assert.ok(devices.querySelector('[data-action="pair-close"]'));
  emit({ type: "pairing_result", attempt: 70, ok: true, peer: "b".repeat(64) });
  assert.match(devices.querySelector('[data-device-status]').textContent, /succeeded/);
  assert.ok(!devices.querySelector('[role="dialog"]'));
  assert.deepEqual(calls.filter(c => c.cmd === "pairing_confirm").map(c => c.args.accept), [true]);
});

for (const mode of ["failure", "no reply"]) {
  for (const incoming of [true, false]) {
    test("a lost decline can be recovered explicitly " + mode + " incoming " + incoming, async t => {
      const state = { awaiting_decision: true, ...liveComparison(71, incoming) };
      let fail, reads = 0;
      const { shell, devices, calls, snapshot, emit, peer, doc } = await pairingWorkspace(t, (_, send, prompt) =>
        deliverComparison(send, prompt, 71, incoming), {
        pairing: state,
        commands: {
          pairing_confirm: () => new Promise((_, reject) => { fail = reject; }),
          pairing_refresh(_, send, prompt) {
            reads++;
            deliverComparison(send, prompt, 71, incoming);
          },
        },
      });
      t.mock.timers.enable({ apis: ["setTimeout"] });
      const dialog = () => devices.querySelector('[role="dialog"]');
      const decline = dialog().querySelector('[data-action="pair-reject"]');
      decline.click();
      decline.click();
      assert.ok(!dialog());
      if (mode === "failure") fail(new Error("private command details"));
      else t.mock.timers.tick(5100);
      await new Promise(setImmediate);
      for (let i = 0; i < 3; i++) {
        snapshot(state);
        deliverComparison(emit, peer, 71, incoming);
      }
      assert.ok(!dialog());
      const reload = checkPairReload(doc, shell);
      const close = doc.querySelector('[data-panel="connect"]').querySelector('[data-action="pairing-close"]');
      assert.equal(!close.closest("[hidden]"), incoming);
      assert.equal(reads, 0);
      reload.click();
      await new Promise(setImmediate);
      assert.equal(reads, 1);
      assert.equal(dialog()?.getAttribute("data-attempt"), "71");
      const updated = dialog();
      if (mode === "no reply") fail(new Error("private late error"));
      await new Promise(setImmediate);
      assert.ok(updated === dialog());
      assert.doesNotMatch(visiblePairingText(devices), /private (command|late)/);
      assert.deepEqual(calls.filter(c => c.cmd === "pairing_confirm").map(c => [c.args.attempt, c.args.accept]), [[71, false]]);
    });
  }
}

test("a decline followed by a lost result cannot strand the outgoing slot", async t => {
  const { devices, shell, doc, calls, peer, emit, snapshot } = await pairingWorkspace(t, null, {
    commands: { pair_with: () => ({attempt: 19}), pairing_confirm: () => new Promise(() => {}) },
  });
  shell.show("connect", true);
  const manual = doc.querySelector('[data-panel="connect"]').querySelector('[data-section="manual"]');
  manual.querySelector('[data-field="host"]').value = "192.168.1.20";
  const pair = manual.querySelector('[data-action="pair"]');
  t.mock.timers.enable({ apis: ["setTimeout"] });
  pair.click();
  await new Promise(setImmediate);
  deliverComparison(emit, peer, 19, false);
  snapshot({ awaiting_decision: true, ...liveComparison(19, false) });
  devices.querySelector('[data-action="pair-reject"]').click();
  snapshot({ awaiting_decision: false });
  t.mock.timers.tick(6000);
  await new Promise(setImmediate);
  assert.ok(!devices.querySelector('[role="dialog"]'));
  assert.ok(shell.show("connect", true));
  assert.ok(!pair.hasAttribute("aria-disabled"));
  assert.equal(calls.filter(c => c.cmd === "pairing_confirm").length, 1);
  assert.ok(!calls.some(c => c.cmd === "pairing_refresh"));
});

test("a late lost decline cannot replace the outcome of the next request", async t => {
  let reject;
  const { devices, calls, peer, emit, snapshot, doc } = await pairingWorkspace(t, null, {
    commands: { pairing_confirm: () => new Promise((_, fail) => { reject = fail; }) },
  });
  t.mock.timers.enable({ apis: ["setTimeout"] });
  deliverComparison(emit, peer, 40, false);
  snapshot({ awaiting_decision: true, ...liveComparison(40, false) });
  devices.querySelector('[data-action="pair-reject"]').click();
  emit({ type: "pairing_result", attempt: 40, ok: false, why: "rejected" });
  deliverComparison(emit, peer, 41, true);
  snapshot({ awaiting_decision: true, ...liveComparison(41, true) });
  emit({ type: "pairing_result", attempt: 41, ok: false, why: "expired" });
  snapshot({ awaiting_decision: false });
  t.mock.timers.tick(6500);
  reject(new Error("late"));
  await new Promise(setImmediate);
  assert.match(devices.querySelector("[data-device-status]").textContent, /expired/);
  assert.equal(calls.filter(c => c.cmd === "pairing_confirm").length, 1);
  assert.ok(doc.querySelector('[data-panel="connect"]').querySelector('[data-action="pairing-retry"]').hidden);
});

// Every request starts in Connect a computer, from the list or an address.
function dialCandidate(doc, shell, name = "") {
  shell.show("connect", true);
  const pair = doc.querySelector('[data-panel="connect"]').querySelectorAll('[data-action="pair"]')
    .find(b => b.getAttribute("aria-label")?.includes(name));
  pair.click();
  return pair;
}
function dialFromNetwork(doc, shell) {
  shell.show("connect", true);
  const manual = doc.querySelector('[data-panel="connect"]').querySelector('[data-section="manual"]');
  manual.querySelector('[data-field="host"]').value = "192.168.1.20";
  const pair = manual.querySelector('[data-action="pair"]');
  pair.click();
  return { pair, manual };
}

for (const incoming of [true, false]) {
  for (const status of ["paired", "rejected", "gagal_simpan", "access_changed"]) {
    test("a missing pairing result recovers a submitted decision " + status + " incoming " + incoming, async t => {
      let late;
      const { doc, shell, devices, snapshot, emit, peer, calls } = await pairingWorkspace(t, null, {
        commands: {
          pair_with: () => ({ attempt: 28 }),
          pairing_confirm: () => new Promise((_, reject) => { late = reject; }),
        },
      });
      const start = !incoming && dialFromNetwork(doc, shell);
      await new Promise(setImmediate);
      deliverComparison(emit, peer, 28, incoming);
      snapshot({ awaiting_decision: true, ...liveComparison(28, incoming) });
      approve(devices);
      const key = incoming ? "incoming_result" : "outgoing_status";
      snapshot({ awaiting_decision: false,
        outgoing_status: { attempt: 28, status: "active" },
        [key]: { attempt: 27, status: "rejected" } });
      await new Promise(setImmediate);
      assert.ok(devices.querySelector('[data-action="pair-close"]'));
      const final = { awaiting_decision: false, [key]: { attempt: 28, status } };
      snapshot(final);
      await new Promise(setImmediate);
      assert.ok(!devices.querySelector('[role="dialog"]'));
      const result = devices.querySelector("[data-device-status]").textContent;
      const expected = { paired: /succeeded/, rejected: /declined/, gagal_simpan: /not save/,
        access_changed: /changed access/ };
      assert.match(result, expected[status]);
      late(new Error("private delayed command"));
      emit({ type: "pairing_result", attempt: 28, ok: status !== "paired", why: "expired" });
      snapshot(final);
      await new Promise(setImmediate);
      assert.equal(devices.querySelector("[data-device-status]").textContent, result);
      assert.ok(!devices.querySelector('[role="dialog"]'));
      if (start) {
        shell.show("connect", true);
        assert.ok(!start.pair.hasAttribute("aria-disabled"));
      }
      assert.deepEqual(calls.filter(c => c.cmd === "pairing_confirm").map(c => [c.args.attempt, c.args.accept]), [[28, true]]);
      assert.ok(!calls.some(c => c.cmd === "diagnose"));
    });
  }
}

for (const command of ["early reply", "late reply", "no reply"]) {
  test("a missing dial result frees both panels before a code " + command, async t => {
    let release;
    const { doc, shell, devices, calls, emit, snapshot } = await pairingWorkspace(t, null, {
      commands: { pair_with: () => command === "early reply" ? { attempt: 34 }
        : new Promise(resolve => { release = resolve; }) },
    });
    const { pair, manual } = dialFromNetwork(doc, shell);
    await new Promise(setImmediate);
    if (command !== "late reply") snapshot({ outgoing_status: { attempt: 34, status: "active" } });
    snapshot({ incoming_result: { attempt: 53, status: "paired" },
      outgoing_status: { attempt: 34, status: "target_window_closed" } });
    if (command === "late reply") release({ attempt: 34 });
    await new Promise(setImmediate);
    assert.ok(!pair.hasAttribute("aria-disabled"));
    assert.match(visiblePairingText(manual), /isn’t accepting requests/);
    assert.ok(!calls.some(c => c.cmd === "diagnose"));
    emit({ type: "pairing_result", attempt: 34, ok: true });
    if (command === "no reply") release({ attempt: 34 });
    await new Promise(setImmediate);
    assert.match(visiblePairingText(manual), /isn’t accepting requests/);
    assert.ok(!devices.querySelector('[role="dialog"]'));
    assert.equal(calls.filter(c => c.cmd === "pair_with").length, 1);
  });
}

test("a dial started before reload stays reserved until the engine finishes", async t => {
  const { doc, shell, snapshot, calls, devices, emit } = await pairingWorkspace(t, null, {
    pairing: { outgoing_status: { attempt: 51, status: "active" } },
  });
  const { pair, manual } = dialFromNetwork(doc, shell);
  await new Promise(setImmediate);
  assert.equal(pair.getAttribute("aria-disabled"), "true");
  assert.ok(!calls.some(c => c.cmd === "pair_with"));
  snapshot({ outgoing_status: { attempt: 51, status: "expired" } });
  await new Promise(setImmediate);
  assert.ok(!pair.hasAttribute("aria-disabled"));
  assert.doesNotMatch(visiblePairingText(manual), /expired/);
  assert.doesNotMatch(devices.querySelector("[data-device-status]").textContent, /expired/);
  pair.click();
  await new Promise(setImmediate);
  assert.equal(calls.filter(c => c.cmd === "pair_with").length, 1);
  emit({ type: "pairing_result", attempt: 51, ok: false, why: "expired" });
  assert.equal(pair.getAttribute("aria-disabled"), "true");
});

for (const late of ["reject", "resolve"]) {
  test("unanswered dial command unlocks only on explicit retry " + late, async t => {
    const replies = [];
    const { doc, shell, calls } = await pairingWorkspace(t, null, {
      commands: { pair_with: () => new Promise((resolve, reject) => replies.push({ resolve, reject })) },
    });
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const { pair, manual } = dialFromNetwork(doc, shell);
    await new Promise(setImmediate);
    t.mock.timers.tick(4999);
    assert.equal(pair.getAttribute("aria-disabled"), "true");
    pair.click();
    t.mock.timers.tick(1);
    await new Promise(setImmediate);
    assert.equal(replies.length, 1);
    assert.ok(!pair.hasAttribute("aria-disabled"));
    assert.match(visiblePairingText(manual), /not confirmed/);
    pair.click();
    pair.click();
    await new Promise(setImmediate);
    replies[0][late](late === "resolve" ? { attempt: 9 } : new Error("private stale dial"));
    await new Promise(setImmediate);
    assert.equal(replies.length, 2);
    assert.equal(pair.getAttribute("aria-disabled"), "true");
    assert.doesNotMatch(visiblePairingText(manual), /not confirmed|private stale/);
    assert.ok(!calls.some(c => c.cmd === "diagnose"));
  });
}

test("a delayed dial reply cannot release a known active request", async t => {
  const { doc, shell, calls, snapshot, emit } = await pairingWorkspace(t, null, {
    commands: { pair_with: () => new Promise(() => {}) },
  });
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { pair, manual } = dialFromNetwork(doc, shell);
  await new Promise(setImmediate);
  snapshot({ outgoing_status: { attempt: 64, status: "active" } });
  t.mock.timers.tick(5100);
  await new Promise(setImmediate);
  assert.equal(pair.getAttribute("aria-disabled"), "true");
  pair.click();
  emit({ type: "pairing_result", attempt: 64, ok: false, why: "rejected" });
  await new Promise(setImmediate);
  assert.ok(!pair.hasAttribute("aria-disabled"));
  assert.match(visiblePairingText(manual), /declined/);
  assert.equal(calls.filter(c => c.cmd === "pair_with").length, 1);
});

for (const closed of [false, true]) {
  for (const first of [false, true]) {
    test("an approval survives the opposite prompt closed " + closed + " finishes first " + first, async t => {
      const { doc, devices, shell, snapshot, emit, peer, calls } = await pairingWorkspace(t, null, {
        commands: { pair_with: () => ({ attempt: 62 }), pairing_confirm() {} },
      });
      const { pair, manual } = dialFromNetwork(doc, shell);
      await new Promise(setImmediate);
      const outgoing_status = { attempt: 62, status: "active" };
      const end = { attempt: 62, status: "paired" };
      const next = { awaiting_decision: true, ...liveComparison(63, true) };
      deliverComparison(emit, peer, 62, false);
      snapshot({ awaiting_decision: true, ...liveComparison(62, false), outgoing_status });
      approve(devices);
      if (closed) devices.querySelector('[data-action="pair-close"]').click();
      await new Promise(setImmediate);
      emit({ ...peer, attempt: 63, initiator: false, fingerprint: "c".repeat(64) });
      snapshot({ ...next, outgoing_status });
      if (first) snapshot({ ...next, outgoing_status: end });
      await new Promise(setImmediate);
      assert.equal(devices.querySelector('[role="dialog"]')?.getAttribute("data-attempt"), "63");
      devices.querySelector('[data-action="pair-reject"]').click();
      emit({ type: "pairing_result", attempt: 63, ok: false, why: "rejected" });
      snapshot({ awaiting_decision: false, outgoing_status: first ? end : outgoing_status });
      await new Promise(setImmediate);
      assert.equal(pair.hasAttribute("aria-disabled"), !first);
      snapshot({ awaiting_decision: false, outgoing_status: end });
      await new Promise(setImmediate);
      assert.ok(!devices.querySelector('[role="dialog"]'));
      assert.ok(shell.show("connect", true));
      assert.ok(!pair.hasAttribute("aria-disabled"));
      assert.match(visiblePairingText(manual), /Paired\./);
      assert.deepEqual(calls.filter(c => c.cmd === "pairing_confirm").map(c => [c.args.attempt, c.args.accept]),
        [[62, true], [63, false]]);
      assert.equal(calls.filter(c => c.cmd === "pair_with").length, 1);
    });
  }
}

test("a slow approval releases on the first idle snapshot after the fallback deadline", async t => {
  const { doc, devices, shell, snapshot, emit, peer, calls } = await pairingWorkspace(t, null, {
    commands: { pair_with: () => ({ attempt: 64 }), pairing_confirm() {} },
  });
  const { pair, manual } = dialFromNetwork(doc, shell);
  await new Promise(setImmediate);
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const outgoing_status = { attempt: 64, status: "active" };
  deliverComparison(emit, peer, 64, false);
  snapshot({ awaiting_decision: true, ...liveComparison(64, false), outgoing_status });
  approve(devices);
  snapshot({ awaiting_decision: false, outgoing_status });
  await new Promise(setImmediate);
  t.mock.timers.tick(181000);
  assert.equal(pair.getAttribute("aria-disabled"), "true");
  snapshot({ awaiting_decision: false });
  await new Promise(setImmediate);
  assert.ok(!devices.querySelector('[role="dialog"]'));
  shell.show("connect", true);
  assert.ok(!pair.hasAttribute("aria-disabled"));
  assert.match(visiblePairingText(manual), /not confirmed/);
  assert.equal(calls.filter(c => c.cmd === "pairing_confirm").length, 1);
});

for (const firstUse of [true, false]) {
  test("hiding Close during an outgoing prompt does not confirm a pending close on first use " + firstUse, async t => {
    const { doc, shell, calls, snapshot, emit, peer } = await pairingWorkspace(t, null, {
      firstUse, commands: { pairing_close: () => new Promise(() => {}) },
    });
    const open = { open_until: Date.now() + 55000, attempts_left: 2 };
    t.mock.timers.enable({ apis: ["setTimeout"] });
    shell.show("connect", true);
    const connect = doc.querySelector('[data-panel="connect"]');
    const stop = connect.querySelector('[data-action="pairing-close"]');
    assert.ok(stop && !stop.hidden);
    stop.click();
    deliverComparison(emit, peer, 71, false);
    snapshot({ ...open, awaiting_decision: true, ...liveComparison(71, false) });
    emit({ type: "pairing_result", attempt: 71, ok: false, why: "expired" });
    snapshot({ ...open, awaiting_decision: false });
    await new Promise(setImmediate);
    shell.show("connect", true);
    assert.ok(!stop.hidden);
    assert.equal(stop.getAttribute("aria-disabled"), "true");
    stop.click();
    assert.equal(calls.filter(c => c.cmd === "pairing_close").length, 1);
    t.mock.timers.tick(5100);
    assert.ok(!stop.hasAttribute("aria-disabled"));
    stop.click();
    assert.equal(calls.filter(c => c.cmd === "pairing_close").length, 2);
  });
}

for (const lateError of [false, true]) {
  test("a displaced approval cannot reappear without a failed send and explicit reload " + lateError, async t => {
    let fail;
    const { doc, devices, shell, snapshot, emit, peer, calls } = await pairingWorkspace(t, null, {
      commands: {
        pair_with: () => ({ attempt: 81 }),
        pairing_confirm: ({ attempt }) => attempt === 81 && new Promise((_, reject) => { fail = reject; }),
        pairing_refresh: (_, send, prompt) => deliverComparison(send, prompt, 81, false),
      },
    });
    const { pair } = dialFromNetwork(doc, shell);
    await new Promise(setImmediate);
    const first = { awaiting_decision: true, ...liveComparison(81, false),
      outgoing_status: { attempt: 81, status: "active" } };
    deliverComparison(emit, peer, 81, false);
    snapshot(first);
    approve(devices);
    deliverComparison(emit, peer, 82, true);
    snapshot({ ...first, ...liveComparison(82, true) });
    if (lateError) fail(new Error("unavailable"));
    await new Promise(setImmediate);
    devices.querySelector('[data-action="pair-reject"]').click();
    emit({ type: "pairing_result", attempt: 82, ok: false, why: "rejected" });
    snapshot(first);
    deliverComparison(emit, peer, 81, false);
    await new Promise(setImmediate);
    assert.ok(!devices.querySelector('[role="dialog"]'));
    assert.equal(calls.filter(c => c.cmd === "pairing_refresh").length, 0);
    if (lateError) {
      checkPairReload(doc, shell).click();
      await new Promise(setImmediate);
      assert.equal(devices.querySelector('[role="dialog"]')?.getAttribute("data-attempt"), "81");
    }
    snapshot({ awaiting_decision: false, outgoing_status: { attempt: 81, status: "expired" } });
    await new Promise(setImmediate);
    assert.ok(!pair.hasAttribute("aria-disabled"));
    assert.ok(!devices.querySelector('[role="dialog"]'));
    assert.deepEqual(calls.filter(c => c.cmd === "pairing_confirm").map(c => [c.args.attempt, c.args.accept]),
      [[81, true], [82, false]]);
  });
}

for (const channel of ["event", "snapshot"]) {
  for (const [status, message] of [["paired", /succeeded/], ["rejected", /declined/], ["gagal_simpan", /not save/]]) {
    test("a previous approval keeps its own result during another comparison " + channel + " " + status, async t => {
      const { doc, devices, shell, snapshot, emit, peer, calls } = await pairingWorkspace(t, null, {
        firstUse: true, commands: { pair_with: () => ({ attempt: 101 }), pairing_confirm() {} },
      });
      dialCandidate(doc, shell);
      await new Promise(setImmediate);
      deliverComparison(emit, { ...peer, name: "Studio Mac" }, 101, false);
      snapshot({ awaiting_decision: true, ...liveComparison(101, false),
        outgoing_status: { attempt: 101, status: "active" } });
      approve(devices);
      await new Promise(setImmediate);
      devices.querySelector('[data-action="pair-close"]').click();
      const other = { ...peer, name: "Backup PC", code: "212349", attempt: 102, initiator: false,
        fingerprint: "c".repeat(64), supports_requests: true };
      emit(other);
      emit({ type: "pairing_review", attempt: 102, request: { files: true } });
      const view = { awaiting_decision: true, ...liveComparison(102, true) };
      snapshot({ ...view, outgoing_status: { attempt: 101, status: "active" } });
      await new Promise(setImmediate);
      const dialog = devices.querySelector('[role="dialog"]');
      const focused = doc.activeElement;
      const original = dialog.querySelector('[data-field="code"]').textContent;
      const finish = () => emit({ type: "pairing_result", attempt: 101, ok: status === "paired", why: status,
        ...(status === "paired" && { peer: "b".repeat(64) }) });
      if (channel === "event") finish();
      else snapshot({ ...view, outgoing_status: { attempt: 101, status } });
      await new Promise(setImmediate);
      assert.equal(devices.querySelector('[role="dialog"]'), dialog);
      assert.equal(doc.activeElement, focused);
      assert.equal(dialog.querySelector('[data-field="code"]').textContent, original);
      const notice = dialog.querySelector("[data-earlier-pairing]");
      assert.ok(notice && !notice.hidden);
      assert.match(visiblePairingText(notice), /Studio Mac/);
      assert.match(visiblePairingText(notice), message);
      assert.doesNotMatch(visiblePairingText(notice), /Backup PC|212349/);
      assert.doesNotMatch(devices.querySelector("[data-device-status]").textContent, /Waiting|Sending/);
      const text = notice.textContent;
      finish();
      assert.equal(notice.textContent, text);
      dialog.querySelector('[data-action="pair-reject"]').click();
      emit({ type: "pairing_result", attempt: 102, ok: false, why: "rejected" });
      await new Promise(setImmediate);
      assert.equal(visiblePairingText(devices.querySelector("[data-earlier-pairing]")).trim(), text);
      assert.match(devices.querySelector("[data-device-status]").textContent, /declined/i);
      assert.deepEqual(calls.filter(c => c.cmd === "pairing_confirm").map(c => [c.args.attempt, c.args.accept]),
        [[101, true], [102, false]]);
    });
  }
}

for (const index of [0, 1]) {
  test("an unacknowledged dial replaces sending text for candidate " + index, async t => {
    let resolve;
    const { doc, calls, shell } = await pairingWorkspace(t, null, {
      firstUse: true, commands: { pair_with: () => new Promise(done => { resolve = done; }) },
    });
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const button = dialCandidate(doc, shell, ["Linux Laptop", "Phone"][index]);
    await new Promise(setImmediate);
    const status = () => visiblePairingText(doc.querySelector('[data-panel="connect"]'));
    assert.match(status(), /Sending pairing/);
    assert.ok(button.hasAttribute("aria-disabled"));
    t.mock.timers.tick(5001);
    assert.ok(!button.hasAttribute("aria-disabled"));
    assert.match(status(), /not confirmed/);
    resolve({ attempt: 95 });
    await new Promise(setImmediate);
    assert.match(status(), /not confirmed/);
    assert.equal(calls.filter(c => c.cmd === "pair_with").length, 1);
  });
}

for (const incoming of [true, false]) {
  test("a delayed prompt cannot reopen a terminal comparison " + incoming, async t => {
    const { devices, snapshot, emit, peer, calls } = await pairingWorkspace(t);
    snapshot({ [incoming ? "incoming_result" : "outgoing_status"]: { attempt: 94, status: "rejected" } });
    deliverComparison(emit, peer, 94, incoming);
    await new Promise(setImmediate);
    assert.ok(!devices.querySelector('[role="dialog"]'));
    deliverComparison(emit, peer, 95, incoming);
    assert.equal(devices.querySelector('[role="dialog"]').getAttribute("data-attempt"), "95");
    assert.ok(!calls.some(c => c.cmd === "pairing_confirm"));
  });
}

test("a detached pairing action cannot dismiss a newer code or submit a second decision", async t => {
  let fail;
  const { devices, emit, peer, calls } = await pairingWorkspace(t, null, {
    commands: { pairing_confirm: () => new Promise((_, reject) => { fail = reject; }) },
  });
  deliverComparison(emit, peer, 96, false);
  const accept = matched(devices).querySelector('[data-action="pair-none"]');
  accept.click();
  const close = devices.querySelector('[data-action="pair-close"]');
  fail(new Error("Unavailable"));
  await new Promise(setImmediate);
  accept.click();
  assert.equal(calls.filter(c => c.cmd === "pairing_confirm").length, 1);
  deliverComparison(emit, peer, 97, true);
  close.click();
  assert.equal(devices.querySelector('[role="dialog"]')?.getAttribute("data-attempt"), "97");
});

for (const order of ["older first", "newer first"]) {
  test("two approved pairings keep the newest follow-up and both results " + order, async t => {
    const { doc, devices, shell, emit, peer, calls } = await pairingWorkspace(t, null, {
      firstUse: true, commands: { pair_with: () => ({ attempt: 104 }), pairing_confirm() {} },
    });
    dialCandidate(doc, shell);
    await new Promise(setImmediate);
    const close = () => devices.querySelector('[data-action="pair-close"]').click();
    const result = (attempt, id) => emit({ type: "pairing_result", ok: true, attempt, peer: id.repeat(64) });
    deliverComparison(emit, { ...peer, name: "Original Mac" }, 104, false);
    approve(devices);
    close();
    emit({ ...peer, attempt: 105, initiator: false, name: "New PC", fingerprint: "c".repeat(64), supports_requests: true });
    emit({ type: "pairing_review", attempt: 105, request: { files: true } });
    matched(devices).querySelector('[data-preset="files"]').click();
    approve(devices);
    await new Promise(setImmediate);
    const primary = () => devices.querySelector("[data-device-status]").textContent;
    if (order === "older first") {
      result(104, "b");
      assert.match(primary(), /Waiting/);
      assert.equal(devices.querySelector('[role="dialog"]').getAttribute("data-attempt"), "105");
    }
    result(105, "c");
    const followup = () => visiblePairingText(devices.querySelector('[data-section="after-pairing"]'));
    const latest = followup();
    if (order === "newer first") result(104, "b");
    await new Promise(setImmediate);
    assert.equal(followup(), latest);
    assert.match(primary(), /succeeded/);
    assert.match(visiblePairingText(devices.querySelector("[data-earlier-pairing]")), /Original Mac.*succeeded/);
    deliverComparison(emit, peer, 106, true);
    assert.doesNotMatch(visiblePairingText(devices.querySelector('[role="dialog"]')), /Original Mac/);
    assert.deepEqual(calls.filter(c => c.cmd === "pairing_confirm").map(c => c.args.attempt), [104, 105]);
  });
}

function checkPairReload(doc, shell) {
  assert.ok(shell.show("connect", true));
  const button = doc.querySelector('[data-panel="connect"]').querySelector('[data-action="pairing-retry"]');
  assert.ok(button && !button.closest("[hidden]"));
  assert.equal(button.textContent, "Reload pairing code");
  assert.ok(!button.hasAttribute("aria-busy") && !button.hasAttribute("aria-disabled"));
  return button;
}

for (const incoming of [false, true]) {
  for (const fail of [false, true]) {
    test("a pending decline survives the opposite prompt " + incoming + " fail " + fail, async t => {
      let rejectFirst, reads = 0;
      const first = { awaiting_decision: true, ...liveComparison(11, incoming) };
      const { doc, devices, shell, snapshot, emit, peer, calls } = await pairingWorkspace(t, null, {
        commands: {
          pairing_confirm: ({ attempt }) => attempt === 11 && new Promise((_, reject) => { rejectFirst = reject; }),
          pairing_refresh: (_, send, prompt) => { reads++; deliverComparison(send, prompt, 11, incoming); },
        },
      });
      t.mock.timers.enable({ apis: ["setTimeout"] });
      const decline = () => devices.querySelector('[data-action="pair-reject"]').click();
      deliverComparison(emit, peer, 11, incoming);
      snapshot(first);
      decline();
      deliverComparison(emit, peer, 12, !incoming);
      snapshot({ ...first, ...liveComparison(12, !incoming) });
      if (fail) rejectFirst(new Error("old decline was not delivered"));
      t.mock.timers.tick(5100);
      await new Promise(setImmediate);
      assert.equal(devices.querySelector('[role="dialog"]')?.getAttribute("data-attempt"), "12");
      decline();
      emit({ type: "pairing_result", attempt: 12, ok: false, why: "rejected" });
      snapshot(first);
      await new Promise(setImmediate);
      assert.ok(!devices.querySelector('[role="dialog"]'));
      assert.equal(reads, 0);
      checkPairReload(doc, shell).click();
      await new Promise(setImmediate);
      assert.equal(reads, 1);
      assert.equal(devices.querySelector('[role="dialog"]')?.getAttribute("data-attempt"), "11");
      assert.deepEqual(calls.filter(c => c.cmd === "pairing_confirm").map(c => [c.args.attempt, c.args.accept]),
        [[11, false], [12, false]]);
    });
  }
}

for (const later of ["success", "failure", "none"]) {
  test("a missed outgoing comparison releases a late command " + later, async t => {
    let release;
    const { doc, shell, snapshot, calls, emit } = await pairingWorkspace(t, null, {
      commands: { pair_with: () => new Promise((resolve, reject) => { release = { resolve, reject }; }),
        pairing_refresh() {} },
    });
    const { pair, manual } = dialFromNetwork(doc, shell);
    await new Promise(setImmediate);
    t.mock.timers.enable({ apis: ["setTimeout"] });
    snapshot({ awaiting_decision: true, ...liveComparison(11, false) });
    await new Promise(setImmediate);
    snapshot({ awaiting_decision: false });
    if (later === "success") release.resolve({ attempt: 11 });
    if (later === "failure") release.reject(new Error("late raw failure"));
    await new Promise(setImmediate);
    t.mock.timers.tick(6200);
    assert.ok(!pair.hasAttribute("aria-disabled"));
    const msg = visiblePairingText(manual);
    assert.doesNotMatch(msg, /Sending pairing|request sent|late raw failure/i);
    assert.match(msg, /not confirmed/i);
    assert.equal(calls.filter(c => c.cmd === "pairing_refresh").length, 1);
    assert.equal(calls.filter(c => c.cmd === "pair_with").length, 1);
    assert.ok(!calls.some(c => c.cmd === "diagnose" || c.cmd === "pairing_confirm"));
    emit({ type: "pairing_result", attempt: 11, ok: false, why: "expired" });
  });
}

for (const second of [true, false]) {
  test("a remounted Reload button leaves busy state after a lost decline " + second, async t => {
    let reads = 0;
    const { doc, devices, shell, snapshot, emit, calls } = await pairingWorkspace(t, null, {
      commands: {
        pairing_confirm: ({ attempt }) => { if (attempt === 11) throw new Error("rejected IPC"); },
        pairing_refresh: (_, send, peer) => {
          if (++reads === 1) return;
          deliverComparison(send, peer, second ? 12 : 11, second);
        },
      },
    });
    const first = { awaiting_decision: true, ...liveComparison(11, false) };
    t.mock.timers.enable({ apis: ["setTimeout"] });
    snapshot(first);
    await new Promise(setImmediate);
    const retry = checkPairReload(doc, shell);
    if (second) snapshot({ ...first, ...liveComparison(12, true) });
    else retry.click();
    await new Promise(setImmediate);
    assert.ok(devices.querySelector('[role="dialog"]'));
    devices.querySelector('[data-action="pair-reject"]').click();
    if (second) {
      emit({ type: "pairing_result", attempt: 12, ok: false, why: "rejected" });
      snapshot(first);
    }
    await new Promise(setImmediate);
    t.mock.timers.tick(5600);
    await new Promise(setImmediate);
    checkPairReload(doc, shell, "connect");
    checkPairReload(doc, shell);
    assert.equal(calls.filter(c => c.cmd === "pairing_confirm").length, 1);
  });
}

for (const result of ["expired", "rejected", "lost"]) {
  test("a withdrawn outgoing dialog replaces stale sending text " + result, async t => {
    const { doc, devices, shell, snapshot, emit, peer, calls } = await pairingWorkspace(t, null, {
      commands: { pair_with: () => ({ attempt: 52 }) },
    });
    const { pair, manual } = dialFromNetwork(doc, shell);
    await new Promise(setImmediate);
    t.mock.timers.enable({ apis: ["setTimeout"] });
    deliverComparison(emit, peer, 52, false);
    snapshot({ awaiting_decision: true, ...liveComparison(52, false) });
    snapshot({ awaiting_decision: false });
    t.mock.timers.tick(500);
    if (result !== "lost") emit({ type: "pairing_result", attempt: 52, ok: false, why: result });
    await new Promise(setImmediate);
    t.mock.timers.tick(6100);
    assert.ok(!devices.querySelector('[role="dialog"]'));
    assert.ok(shell.show("connect", true));
    assert.ok(!pair.hasAttribute("aria-disabled"));
    assert.match(visiblePairingText(manual), result === "lost" ? /not confirmed/ : result === "expired" ? /expired/ : /declined/);
    assert.ok(!calls.some(c => c.cmd === "diagnose" || c.cmd === "pairing_confirm"));
  });
}

for (const late of [true, false]) {
  test("an approval without a terminal snapshot can recover " + late, async t => {
    const { doc, devices, shell, snapshot, emit, peer, calls } = await pairingWorkspace(t, null, {
      commands: { pair_with: () => ({ attempt: 53 }), pairing_confirm() {} },
    });
    const { pair, manual } = dialFromNetwork(doc, shell);
    await new Promise(setImmediate);
    t.mock.timers.enable({ apis: ["setTimeout"] });
    deliverComparison(emit, peer, 53, false);
    snapshot({ awaiting_decision: true, ...liveComparison(53, false) });
    approve(devices);
    snapshot({ awaiting_decision: false });
    await new Promise(setImmediate);
    t.mock.timers.tick(500);
    assert.equal(pair.getAttribute("aria-disabled"), "true");
    if (late) emit({ type: "pairing_result", attempt: 53, ok: true, peer: "b".repeat(64) });
    t.mock.timers.tick(300000);
    await new Promise(setImmediate);
    assert.ok(!devices.querySelector('[role="dialog"]'));
    shell.show("connect", true);
    assert.ok(!pair.hasAttribute("aria-disabled"));
    assert.match(visiblePairingText(manual), late ? /Paired\./ : /not confirmed/);
    assert.equal(calls.filter(c => c.cmd === "pairing_confirm").length, 1);
    assert.equal(calls.filter(c => c.cmd === "pair_with").length, 1);
  });
}

test("a lost review is recovered once without overwriting a local permission change", async t => {
  const waiting = { awaiting_decision: true, ...liveComparison(7, true, true) };
  const { snapshot, devices, calls } = await pairingWorkspace(t, (_, send, prompt) =>
    deliverComparison(send, prompt, 7, true, true), {
    pairing: waiting, commands: { pairing_refresh(_, send, prompt) { deliverComparison(send, prompt, 7, true); } },
  });
  assert.ok(!canDecide(devices));
  assert.equal(calls.filter(c => c.cmd === "pairing_refresh").length, 0);
  const ready = { awaiting_decision: true, ...liveComparison(7, true) };
  snapshot(ready);
  await new Promise(setImmediate);
  assert.ok(canDecide(devices));
  const files = devices.querySelector('[data-dperm="files_receive"]');
  assert.equal(files.checked, false);
  files.checked = true;
  files.dispatch("change");
  snapshot(ready);
  snapshot({ ...ready, incoming_review: { attempt: 7, until: Date.now() + 50000 } });
  assert.equal(devices.querySelector('[data-dperm="files_receive"]').checked, true);
  assert.equal(calls.filter(c => c.cmd === "pairing_refresh").length, 1);
});

test("a successful comparison beats an older unanswered refresh and a stale snapshot", async t => {
  const first = { awaiting_decision: true, ...liveComparison(17, true) };
  let release, reads = 0;
  const pending = new Promise(resolve => { release = resolve; });
  const { snapshot, devices, calls, emit, peer } = await pairingWorkspace(t, null, {
    pairing: first, commands: {
      pairing_refresh(_, send, prompt) {
        if (++reads === 1) return pending;
        deliverComparison(send, prompt, 18, false);
      },
    },
  });
  emit({ type: "pairing_result", attempt: 17, ok: false, why: "expired" });
  snapshot(first);
  assert.equal(reads, 1);
  const next = { awaiting_decision: true, ...liveComparison(18, false) };
  snapshot(next);
  await new Promise(setImmediate);
  assert.equal(reads, 2);
  release();
  await new Promise(setImmediate);
  deliverComparison(emit, peer, 17, true);
  assert.equal(devices.querySelector('[role="dialog"]')?.getAttribute("data-attempt"), "18");
  assert.ok(!calls.some(c => c.cmd === "pairing_confirm"));
});

for (const incoming of [true, false]) {
  for (const completed of [true, false]) {
    test("crossed startup events keep the unanswered code recoverable " + incoming + " " + completed, async t => {
      const older = { awaiting_decision: true, ...liveComparison(11, !incoming) };
      const both = { ...older, ...liveComparison(12, incoming) };
      const end = { type: "pairing_result", attempt: 12, ok: false, why: "expired" };
      const { devices, calls, emit, snapshot } = await pairingWorkspace(t, (_, send, prompt) => {
        deliverComparison(send, prompt, 11, !incoming);
        deliverComparison(send, prompt, 12, incoming);
        if (completed) send(end);
      }, {
        pairing: completed ? older : both,
        commands: { pairing_refresh(_, send, prompt) { deliverComparison(send, prompt, 11, !incoming); } },
      });
      const dialog = () => devices.querySelector('[role="dialog"]');
      if (!completed) {
        assert.equal(dialog()?.getAttribute("data-attempt"), "12");
        emit(end);
        snapshot(older);
      }
      snapshot(older);
      await new Promise(setImmediate);
      assert.equal(dialog()?.getAttribute("data-attempt"), "11");
      assert.equal(calls.filter(c => c.cmd === "pairing_refresh").length, 1);
      assert.ok(!calls.some(c => c.cmd === "pairing_confirm"));
    });
  }
}

test("an incoming request can still be closed before access arrives when both codes are missing", async t => {
  const { doc, shell, calls } = await pairingWorkspace(t, null, {
    pairing: { awaiting_decision: true, ...liveComparison(11, false), ...liveComparison(12, true, true) },
    commands: { pairing_refresh() {} },
  });
  assert.ok(shell.show("connect"));
  const close = doc.querySelector('[data-panel="connect"]').querySelector('[data-action="pairing-close"]');
  assert.ok(close && !close.closest("[hidden]"));
  close.click();
  assert.deepEqual(calls.filter(c => /^(pairing_|pair_with)/.test(c.cmd)).map(c => c.cmd),
    ["pairing_refresh", "pairing_close"]);
});

test("an incomplete review can be reloaded inside its dialog without allowing access", async t => {
  let reads = 0;
  const waiting = { awaiting_decision: true, ...liveComparison(7, true, true) };
  const { snapshot, devices, doc, calls } = await pairingWorkspace(t, (_, send, prompt) =>
    deliverComparison(send, prompt, 7, true, true), {
    pairing: waiting, commands: { pairing_refresh(_, send, prompt) {
      if (++reads === 1) return;
      deliverComparison(send, prompt, 7, true);
    } },
  });
  const dialog = () => devices.querySelector('[role="dialog"]');
  assert.ok(!canDecide(devices));
  const button = () => dialog().querySelector('[data-action="pairing-retry"]');
  assert.ok(!button() || button().hidden);
  snapshot({ awaiting_decision: true, ...liveComparison(7, true) });
  await new Promise(setImmediate);
  assert.equal(reads, 1);
  assert.ok(button() && !button().closest("[hidden]"));
  assert.match(button().textContent, /reload request/i);
  assert.ok(dialog().querySelector('[data-action="pair-accept"]').disabled);
  button().focus();
  button().click();
  await new Promise(setImmediate);
  assert.equal(reads, 2);
  assert.equal(doc.activeElement, dialog());
  assert.ok(!dialog().querySelector('[data-action="pair-accept"]').disabled);
  assert.ok(filesRequested(devices));
  assert.ok(!button() || button().hidden);
  assert.ok(!calls.some(c => c.cmd === "pairing_confirm"));
});

test("a failed manual code reload gives feedback, keeps focus and re-enables the button", async t => {
  let reads = 0;
  const { doc, shell, calls } = await pairingWorkspace(t, null, {
    pairing: { awaiting_decision: true, ...liveComparison(33, false) },
    commands: { pairing_refresh() { reads++; throw new Error("private IPC failure"); } },
  });
  const button = checkPairReload(doc, shell);
  button.focus();
  button.click();
  button.click();
  assert.match(button.textContent, /loading/i);
  await new Promise(setImmediate);
  assert.equal(reads, 2);
  assert.equal(doc.activeElement, button);
  assert.equal(button.hasAttribute("aria-disabled"), false);
  assert.match(visiblePairingText(doc), /still unavailable/i);
  assert.doesNotMatch(visiblePairingText(doc), /private IPC failure/);
  assert.ok(!calls.some(c => c.cmd === "pairing_confirm"));
});

for (const incoming of [true, false]) {
  test("reordered startup prompts never dismiss the newer unanswered request " + incoming, async t => {
    const older = { awaiting_decision: true, ...liveComparison(11, !incoming) };
    const both = { ...older, ...liveComparison(12, incoming) };
    let remaining = false;
    const { devices, calls, emit, snapshot } = await pairingWorkspace(t, (_, send, prompt) => {
      deliverComparison(send, prompt, 12, incoming);
      deliverComparison(send, prompt, 11, !incoming);
    }, {
      pairing: both, commands: { pairing_refresh(_, send, prompt) {
        deliverComparison(send, prompt, remaining ? 11 : 12, remaining ? !incoming : incoming);
      } },
    });
    const dialog = () => devices.querySelector('[role="dialog"]');
    assert.equal(dialog()?.getAttribute("data-attempt"), "12");
    assert.ok(!calls.some(c => c.cmd === "pairing_confirm" || c.cmd === "pairing_refresh"));
    if (incoming) assert.ok(filesRequested(devices));
    remaining = true;
    emit({ type: "pairing_result", attempt: 12, ok: false, why: "expired" });
    snapshot(older);
    await new Promise(setImmediate);
    assert.equal(dialog()?.getAttribute("data-attempt"), "11");
    assert.equal(calls.filter(c => c.cmd === "pairing_refresh").length, 1);
    assert.ok(!calls.some(c => c.cmd === "pairing_confirm"));
  });
}

for (const incoming of [true, false]) {
  test("a missing comparison reserves Pair until the current request ends " + incoming, async t => {
    const { shell, calls, doc, snapshot, emit } = await pairingWorkspace(t, null, {
      pairing: { awaiting_decision: true, ...liveComparison(79, incoming) },
      commands: { pairing_refresh() {} },
    });
    assert.ok(shell.show("connect", true));
    const manual = doc.querySelector('[data-panel="connect"]').querySelector('[data-section="manual"]');
    const input = manual.querySelector('[data-field="host"]');
    input.value = "192.168.1.20";
    const pair = manual.querySelector('[data-action="pair"]');
    assert.equal(pair.getAttribute("aria-disabled"), "true");
    pair.click();
    input.dispatch("keydown", { key: "Enter", preventDefault() {} });
    await new Promise(setImmediate);
    assert.ok(!calls.some(c => c.cmd === "pair_with"));
    emit({ type: "pairing_result", attempt: 79, ok: false, why: "expired" });
    snapshot({ awaiting_decision: false });
    assert.equal(pair.hasAttribute("aria-disabled"), false);
    assert.equal(input.value, "192.168.1.20");
    pair.click();
    await new Promise(setImmediate);
    assert.equal(calls.filter(c => c.cmd === "pair_with").length, 1);
  });
}

test("a lost comparison is retrieved only after the pairing listener is ready", async t => {
  let release;
  const wait = new Promise(resolve => { release = resolve; });
  const { shell, devices, doc, calls, active } = await pairingWorkspace(t, () => wait, {
    pairing: { awaiting_decision: true },
    commands: { pairing_refresh(_, emit, peer) {
      emit({ ...peer, initiator: false, supports_requests: true, fingerprint: "b".repeat(64) });
      emit({ type: "pairing_review", attempt: peer.attempt, request: { files: true } });
    } },
  });
  assert.equal(active.size, 0);
  assert.equal(calls.filter(c => c.cmd === "pairing_refresh").length, 0);
  release();
  await new Promise(setImmediate);
  assert.equal(active.size, 1);
  assert.equal(calls.filter(c => c.cmd === "pairing_refresh").length, 1);
  const dialog = devices.querySelector('[role="dialog"]');
  assert.ok(dialog && !devices.hidden && doc.activeElement === dialog);
  assert.ok(filesRequested(devices));
  assert.ok(!devices.querySelector('[data-preset="control"]'));
  assert.ok(![...devices.querySelectorAll("[data-dperm]")].some(input => input.checked));
  assert.ok(!calls.some(c => ["pairing_confirm", "pairing_open", "pair_with", "pairing_close"].includes(c.cmd)));
  assert.equal(shell.show("home"), false);
});

test("retrieving the active comparison survives an initial listener failure", async t => {
  const { calls, devices } = await pairingWorkspace(t, n => {
    if (n === 1) throw new Error("registration failed");
  }, {
    pairing: { awaiting_decision: true },
    commands: { pairing_refresh(_, emit, peer) { emit({ ...peer, initiator: true }); } },
  });
  assert.ok(devices.querySelector('[role="dialog"]'));
  assert.equal(calls.filter(c => c.cmd === "pairing_refresh").length, 1);
  assert.ok(!calls.some(c => ["pairing_confirm", "pairing_open", "pair_with", "pairing_close"].includes(c.cmd)));
});

test("a received pairing prompt never triggers another startup comparison", async t => {
  const { calls, devices } = await pairingWorkspace(t, (_, send, peer) => send(peer),
    { pairing: { awaiting_decision: true } });
  assert.ok(devices.querySelector('[role="dialog"]'));
  assert.ok(!calls.some(c => c.cmd === "pairing_refresh"));
});

test("a broken comparison can be closed in Connect a computer without answering", async t => {
  const { shell, doc, calls } = await pairingWorkspace(t, null, {
    firstUse: true, pairing: { awaiting_decision: true, open_until: null, closed_reason: "expired" },
    commands: { pairing_refresh() { throw new Error("private native error"); } },
  });
  for (const panel of ["home", "devices", "connect"]) {
    assert.ok(shell.show(panel));
    const root = doc.querySelector(`[data-panel="${panel}"]`);
    const close = root.querySelector('[data-action="pairing-close"]');
    assert.doesNotMatch(visiblePairingText(root), /private native error/);
    assert.equal(!!close && !close.closest("[hidden]") && !close.disabled, panel === "connect", panel);
    if (panel === "connect") { close.click(); close.click(); }
  }
  assert.deepEqual(calls.filter(c => /^(pairing_|pair_with)/.test(c.cmd)).map(c => c.cmd),
    ["pairing_refresh", "pairing_close"]);
});

test("an active comparison remains cancellable after Devices goes away", async t => {
  const { shell, doc, calls } = await pairingWorkspace(t, (_, send, peer) =>
    send({ ...peer, initiator: false, supports_requests: true }), {
    pairing: { awaiting_decision: true }, commands: { pairing_confirm: () => new Promise(() => {}) },
  });
  shell.mounted.devices.unmount();
  await new Promise(setImmediate);
  assert.ok(shell.show("connect", true));
  const close = doc.querySelector('[data-panel="connect"]').querySelector('[data-action="pairing-close"]');
  assert.ok(close && !close.closest("[hidden]"));
  close.click();
  assert.deepEqual(calls.filter(c => c.cmd === "pairing_confirm").map(c => c.args.accept), [false]);
  assert.equal(calls.filter(c => c.cmd === "pairing_close").length, 1);
});

test("a result received without Devices still retires the missing code", async t => {
  const { shell, emit, calls, peer } = await pairingWorkspace(t);
  shell.mounted.devices.unmount();
  emit({ type: "pairing_result", attempt: peer.attempt, ok: false, why: "expired" });
  emit();
  await new Promise(setImmediate);
  assert.ok(!calls.some(c => c.cmd === "pairing_confirm"));
  assert.ok(shell.show("home", true));
});

test("replaying an old prompt after many completed pairings cannot take focus", async t => {
  const { shell, emit, calls, devices, peer } = await pairingWorkspace(t);
  for (let attempt = 1; attempt < 64; attempt++) emit({ type: "pairing_result", attempt, ok: true });
  shell.show("home", true);
  emit({ ...peer, attempt: 1 });
  assert.equal(devices.querySelector('[role="dialog"]'), null);
  assert.ok(devices.hidden);
  assert.ok(!calls.some(c => c.cmd === "pairing_confirm"));
});

for (const [accept, ok, why, message] of [
  [true, true, null, /Pairing succeeded/],
  [true, false, "gagal_simpan", /save the pairing/],
  [false, false, "rejected", /declined/],
]) {
  test("Devices retains a final result before either command reply " + (why || "success"), async t => {
    let acknowledge, confirm;
    const { doc, devices, calls, peer, emit, shell } = await pairingWorkspace(t, null, {
      firstUse: true, commands: {
        pair_with: () => new Promise(resolve => { acknowledge = resolve; }),
        pairing_confirm: () => new Promise(resolve => { confirm = resolve; }),
      },
    });
    shell.show("connect", true);
    const manual = doc.querySelector('[data-panel="connect"]').querySelector('[data-section="manual"]');
    manual.querySelector('[data-field="host"]').value = "192.168.1.20";
    manual.querySelector('[data-action="pair"]').click();
    await new Promise(setImmediate);
    emit({ ...peer, initiator: true });
    if (accept) approve(devices);
    else devices.querySelector('[data-action="pair-reject"]').click();
    const status = () => devices.querySelector("[data-device-status]").textContent;
    emit({ type: "pairing_result", attempt: peer.attempt, ok, why });
    const terminal = status();
    assert.match(terminal, message);
    acknowledge({ attempt: peer.attempt });
    await new Promise(setImmediate);
    confirm();
    await new Promise(setImmediate);
    assert.equal(status(), terminal);
    assert.ok(!devices.querySelector('[role="dialog"]'));
    assert.deepEqual(calls.filter(c => c.cmd === "pairing_confirm").map(c => c.args.accept), [accept]);
    assert.match(manual.querySelector(ok ? '[data-role="status"]' : '[data-role="error"]').textContent, ok ? /Paired/ : message);
  });
}

test("one pairing listener opens a visible dialog even when further registrations fail", async t => {
  const { peer, devices, shell, doc, active, emit, calls } = await pairingWorkspace(t, n => {
    if (n > 1) throw new Error("duplicate listener");
  });
  shell.show("connect", true);
  const manual = doc.querySelector('[data-panel="connect"]').querySelector('[data-section="manual"]');
  manual.querySelector('[data-field="host"]').value = "192.168.1.20";
  manual.querySelector('[data-action="pair"]').click();
  await new Promise(setImmediate);
  assert.equal(calls.filter(c => c.cmd === "pair_with").length, 1);
  emit({ ...peer, initiator: true });
  const dialog = devices.querySelector('[role="dialog"]');
  assert.ok(dialog && !devices.hidden, "the code must be visible before other panels are blocked");
  assert.ok(doc.activeElement === dialog);
  assert.equal(active.size, 1);
  doc.dispatch("keydown", { key: "Escape", preventDefault() {} });
  await new Promise(setImmediate);
  assert.deepEqual(calls.filter(c => c.cmd === "pairing_confirm").map(c => c.args.accept), [false]);
  assert.ok(shell.show("home", true));
});

test("an open receiver recovers its pairing listener without a second pairing command", async t => {
  const { emit, devices, shell, active, calls } = await pairingWorkspace(t, n => {
    if (n === 1) throw new Error("initial registration interrupted");
  });
  shell.show("home");
  emit();
  assert.equal(active.size, 1);
  assert.ok(devices.querySelector('[role="dialog"]') && !devices.hidden);
  assert.equal(calls.filter(c => ["pairing_open", "pairing_close", "pairing_confirm"].includes(c.cmd)).length, 0);
});

test("an incoming code and the first review survive workspace startup without automatic approval", async t => {
  const { devices, calls } = await pairingWorkspace(t, (n, send, peer) => {
    const attempt = peer.attempt;
    send({ ...peer, fingerprint: "b".repeat(64), initiator: false, supports_requests: true });
    send({ type: "pairing_review", attempt, request: { files: true } });
    send({ type: "pairing_review", attempt, request: { control: true } });
  });
  assert.ok(!devices.hidden && devices.querySelector('[role="dialog"]'));
  assert.ok(filesRequested(devices));
  assert.ok(!devices.querySelector('[data-preset="control"]'));
  assert.ok(![...devices.querySelectorAll("[data-dperm]")].some(input => input.checked));
  assert.ok(canDecide(devices));
  assert.ok(!calls.some(c => ["pairing_confirm", "pairing_open"].includes(c.cmd)));
});

test("an incoming code completed during startup cannot open a stale comparison", async t => {
  const { emit, devices, calls } = await pairingWorkspace(t, (n, send, peer) => {
    send(peer);
    send({ type: "pairing_result", attempt: peer.attempt, ok: false, why: "expired" });
  });
  emit();
  assert.ok(devices.hidden);
  assert.equal(devices.querySelector('[role="dialog"]'), null);
  assert.ok(!calls.some(c => c.cmd === "pairing_confirm"));
});

test("pairing listener recovery stays visible and an explicit retry does not reopen the window", async t => {
  let broken = true;
  const { shell, devices, calls, doc, active, emit } = await pairingWorkspace(t, () => {
    if (broken) throw new Error("internal registration detail");
  });
  const notice = doc.querySelector("[data-notice]");
  assert.match(notice.textContent, /Pairing status is unavailable/);
  assert.doesNotMatch(notice.textContent, /internal/);
  assert.equal(active.size, 0);
  broken = false;
  shell.show("connect", true);
  const manual = doc.querySelector('[data-panel="connect"]').querySelector('[data-section="manual"]');
  manual.querySelector('[data-field="host"]').value = "192.168.1.20";
  manual.querySelector('[data-action="pair"]').click();
  await new Promise(setImmediate);
  assert.equal(active.size, 1);
  assert.equal(calls.filter(c => c.cmd === "pair_with").length, 1);
  assert.ok(!calls.some(c => c.cmd === "pairing_open"));
  assert.doesNotMatch(notice.textContent, /Pairing status is unavailable/);
  emit();
  assert.ok(!devices.hidden && devices.querySelector('[role="dialog"]'));
});

test("losing the comparison panel releases an unanswered request and allows navigation", async t => {
  const { emit, shell, devices, calls, peer } = await pairingWorkspace(t);
  emit();
  assert.ok(devices.querySelector('[role="dialog"]'));
  shell.mounted.devices.unmount();
  shell.mounted.devices.unmount();
  emit();
  await new Promise(setImmediate);
  assert.ok(shell.show("home", true));
  assert.equal(devices.querySelector('[role="dialog"]'), null);
  const answers = calls.filter(c => c.cmd === "pairing_confirm");
  assert.equal(answers.length, 1);
  assert.equal(answers[0].args.attempt, peer.attempt);
  assert.equal(answers[0].args.accept, false);
  assert.ok(Object.values(answers[0].args.perms).every(v => v === false));
});

test("Network never starts a blind pairing when Devices is unavailable", async t => {
  const { shell, doc, calls, emit, peer } = await pairingWorkspace(t);
  shell.mounted.devices.unmount();
  shell.show("connect", true);
  const manual = doc.querySelector('[data-panel="connect"]').querySelector('[data-section="manual"]');
  manual.querySelector('[data-field="host"]').value = "192.168.1.20";
  manual.querySelector('[data-action="pair"]').click();
  await new Promise(setImmediate);
  assert.equal(calls.filter(c => c.cmd === "pair_with").length, 0);
  assert.match(manual.querySelector('[data-role="error"]').textContent, /Reopen Tetituts/);
  emit();
  emit();
  await new Promise(setImmediate);
  assert.deepEqual(calls.filter(c => c.cmd === "pairing_confirm").map(c => [c.args.attempt, c.args.accept]),
    [[peer.attempt, false]]);
  assert.ok(shell.show("home", true));
});

test("losing Devices after approval never declines or submits the same code again", async t => {
  const { shell, devices, calls, emit, peer } = await pairingWorkspace(t);
  emit({ ...peer, initiator: true });
  approve(devices);
  shell.mounted.devices.unmount();
  emit({ ...peer, initiator: true });
  await new Promise(setImmediate);
  assert.deepEqual(calls.filter(c => c.cmd === "pairing_confirm").map(c => c.args.accept), [true]);
});

test("closing the entire workspace only detaches the pairing listener", async t => {
  const { shell, emit, calls, active } = await pairingWorkspace(t);
  emit();
  shell.stop();
  emit();
  await new Promise(setImmediate);
  assert.equal(active.size, 0);
  assert.ok(!calls.some(c => c.cmd === "pairing_confirm"));
});

test("a repeated pairing prompt cannot steal focus from the current decision", async t => {
  const { emit, devices, doc } = await pairingWorkspace(t);
  emit();
  const reject = devices.querySelector('[data-action="pair-reject"]');
  reject.focus();
  emit();
  await Promise.resolve();
  assert.ok(doc.activeElement === reject);
  assert.ok(devices.querySelector('[data-action="pair-reject"]') === reject);
});

test("a pairing prompt replayed after a local decline cannot switch the current view", async t => {
  const { emit, devices, shell, doc } = await pairingWorkspace(t);
  emit();
  devices.querySelector('[data-action="pair-reject"]').click();
  await new Promise(setImmediate);
  shell.show("connect", true);
  const host = doc.querySelector('[data-field="host"]');
  host.focus();
  emit();
  await Promise.resolve();
  assert.ok(devices.hidden && doc.activeElement === host);
  assert.ok(!devices.querySelector('[role="dialog"]'));
});

test("a late pairing prompt cannot take focus or switch away from a different panel", async () => {
  const { env, shell, doc, visible } = await boot(undefined, { noTransfers: true });
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); };
  try {
    const prompt = env.raw.events.event_pairing_prompt;
    env.ipc.emit(env.ipc.EVENTS.pairing, { type: "pairing_result", attempt: prompt.attempt, ok: true });
    doc.querySelector('[data-nav="settings"]').click();
    doc.querySelector('[data-view="connect"]').click();
    assert.ok(visible("connect"));
    const host = doc.querySelector('[data-panel="connect"]').querySelector('[data-field="host"]');
    host.focus();
    env.ipc.emit(env.ipc.EVENTS.pairing, prompt);
    await Promise.resolve();
    assert.ok(visible("connect") && !visible("devices"));
    assert.ok(focused.at(-1) === host);
    assert.equal(doc.querySelector('[data-panel="devices"]').querySelector('[role="dialog"]'), null);
  } finally { delete Element.prototype.focus; shell.stop(); env.state.reset(); }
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

test("the network shortcut opens the Network page before focusing the port", async t => {
  const { env, shell, doc } = await boot();
  t.after(() => { shell.stop(); env.state.reset(); });
  const port = doc.querySelector('[data-panel="settings"]').querySelector('[data-field="port"]');
  port.focus = () => { if (!port.closest("[data-page]").hidden) doc.activeElement = port; };
  shell.ctx.show("settings", { network: true });
  assert.ok(doc.activeElement === port);
});

test("Settings pages are tabs, and Back returns to the page that was left", async t => {
  const { env, shell, doc, visible } = await boot();
  t.after(() => { shell.stop(); env.state.reset(); });
  const settings = doc.querySelector('[data-panel="settings"]');
  const view = name => doc.querySelector(`[data-view="${name}"]`);
  const page = () => settings.querySelectorAll("[data-page]").filter(p => !p.hidden).map(p => p.getAttribute("data-page")).join();
  const current = () => doc.querySelectorAll("[data-view]").filter(b => b.hasAttribute("aria-current")).map(b => b.getAttribute("data-view")).join();
  doc.querySelector('[data-nav="settings"]').click();
  assert.equal(page(), "general");
  for (const [name, wanted] of [["settings/input", "input"], ["settings/network", "network"], ["settings/advanced", "advanced"], ["settings", "general"]]) {
    view(name).click();
    assert.ok(visible("settings"));
    assert.equal(page(), wanted);
    assert.equal(current(), name);
    assert.equal(view(name).hidden, false);
  }
  view("settings/network").click();
  settings.querySelector('[data-action="open-connect"]').click();
  assert.ok(visible("connect"));
  assert.equal(view("settings/network").hidden, true);
  doc.querySelector("[data-back]").click();
  assert.ok(visible("settings"));
  assert.equal(page(), "network");
  assert.equal(current(), "settings/network");
  doc.querySelector('[data-nav="home"]').click();
  doc.querySelector('[data-nav="settings"]').click();
  assert.equal(page(), "general", "the main menu always starts on General");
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

test("a failed capture on a Mac without input permissions opens System permissions", async () => {
  const { env, doc, shell } = await boot();
  shell.ctx.os = "macos";
  const s = shell.ctx.state.get();
  env.ipc.emit(env.ipc.EVENTS.state, { ...s, os_permissions: { ...s.os_permissions, listen_events: "denied" } });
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
    const pending = el.textContent;
    assert.match(pending, /Resolve file names/);
    const a = shell.ctx.notify("Pesan A");
    shell.ctx.dismiss_notice(a);
    assert.equal(el.textContent, pending);
    const b = shell.ctx.notify("Pesan B");
    shell.ctx.notify("Pesan C");
    shell.ctx.dismiss_notice(b); // sudah digantikan C: C tetap tampil
    assert.match(el.children.length ? [el.textContent, ...el.children.map((c) => c.textContent)].join(" ") : el.textContent, /Pesan C/);
  } finally { shell.stop(); env.state.reset(); }
});

test("return control while the workspace cannot read its first snapshot", async t => {
  const { ipc, state, raw } = await setupFake();
  ipc.useReal();
  const app = await import(pathToFileURL(path.join(UI_DIR, "app.js")).href);
  const doc = createDocument([]);
  const recovery = doc.createElement("div");
  recovery.setAttribute("data-state-recovery", "");
  const main = doc.appendChild(doc.createElement("main"));
  main.focus = () => { doc.activeElement = main; };
  main.appendChild(recovery);
  const button = doc.createElement("button");
  button.setAttribute("data-recover-control", "");
  doc.activeElement = button;
  const status = doc.createElement("span");
  status.setAttribute("data-recover-status", "");
  recovery.append(button, status);
  let shell, allowRead = false, result, attempts = 0;
  globalThis.__TAURI__ = {
    event: { async listen() { return () => {}; } },
    core: { async invoke(cmd) {
      if (cmd === "app_state") {
        if (!allowRead) throw new Error("No snapshot");
        return raw.state;
      }
      assert.equal(cmd, "recover_control");
      attempts++;
      return new Promise((resolve, reject) => { result = { resolve, reject }; });
    } },
  };
  t.after(() => { shell?.stop(); delete globalThis.__TAURI__; ipc.useReal(); state.reset(); });
  shell = await app.start(doc);
  assert.equal(recovery.hidden, false);
  button.click();
  button.click();
  await new Promise(setImmediate);
  assert.equal(attempts, 1);
  assert.equal(button.getAttribute("aria-disabled"), "true");
  assert.match(status.textContent, /requesting.*return shortcut/i);
  assert.equal(doc.activeElement, button);
  result.reject(new Error("Not available"));
  await new Promise(setImmediate);
  assert.match(status.textContent, /could not.*return shortcut/i);
  assert.ok(!button.hasAttribute("aria-disabled"));
  assert.equal(doc.activeElement, button);
  button.click();
  await new Promise(setImmediate);
  result.resolve(false);
  await new Promise(setImmediate);
  assert.match(status.textContent, /no active/i);
  assert.ok(!recovery.hidden);
  button.click();
  await new Promise(setImmediate);
  result.resolve(true);
  await new Promise(setImmediate);
  assert.match(status.textContent, /requested/i);
  assert.doesNotMatch(status.textContent, /restored|returned|success/i);
  assert.equal(recovery.hidden, false);
  allowRead = true;
  button.click();
  await new Promise(setImmediate);
  result.resolve(true);
  await new Promise(setImmediate);
  assert.ok(recovery.hidden);
  assert.equal(doc.activeElement, main);
  assert.equal(status.textContent, "");
  assert.equal(attempts, 4);
  button.click();
  await new Promise(setImmediate);
  assert.equal(attempts, 4);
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
  const status = doc.createElement("p");
  status.setAttribute("data-state-status", "");
  const main = doc.appendChild(doc.createElement("main"));
  recovery.hidden = true;
  main.appendChild(recovery).append(status, retry);
  assert.match(fs.readFileSync(path.join(UI_DIR, "index.html"), "utf8"), /<p [^>]*data-state-status[^>]*aria-live="polite"/);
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
    doc.activeElement = retry;
    retry.click(); retry.click();
    assert.match(status.textContent, /checking status/i);
    assert.equal(retry.getAttribute("aria-busy"), "true");
    assert.ok(!main.hasAttribute("aria-busy"), "the live message stays available during a retry");
    await new Promise(setImmediate);
    assert.equal(snapshots, 1);
    assert.equal(recovery.hidden, false);
    assert.match(status.textContent, /still unavailable.*retry/i);
    assert.ok(!retry.hasAttribute("aria-busy"));
    assert.equal(doc.activeElement, retry);
    retry.click();
    assert.match(status.textContent, /checking status/i);
    await new Promise(setImmediate);
    assert.equal(recovery.hidden, true);
    retry.click();
    await new Promise(setImmediate);
    assert.equal(snapshots, 2, "a late click cannot restart a working connection");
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
  const control = doc.createElement("button");
  control.setAttribute("data-recover-control", "");
  const message = doc.createElement("p");
  message.setAttribute("data-recover-status", "");
  doc.appendChild(recovery).append(retry, control, message);
  let failControl;
  ipc.useFake({ handlers: {
    app_state: () => finish ? raw.state : new Promise(resolve => { finish = resolve; }),
    recover_control: () => new Promise((_, reject) => { failControl = reject; }),
  } });
  const loading = start(doc);
  await new Promise(setImmediate);
  assert.equal(typeof finish, "function");
  t.mock.timers.tick(10000);
  await new Promise(setImmediate);
  assert.equal(recovery.hidden, false);
  assert.ok(!retry.disabled && !retry.hasAttribute("aria-disabled"));
  const shell = await loading;
  t.after(() => shell.stop());
  await assert.rejects(shell.ctx.ipc.invoke("clipboard_send"), /Retry/);
  control.click();
  t.mock.timers.tick(60000);
  await new Promise(setImmediate);
  control.click();
  assert.equal(ipc.calls().filter(c => c.cmd === "recover_control").length, 1);
  assert.match(message.textContent, /return shortcut/i);
  assert.ok(!retry.hasAttribute("aria-disabled"));
  retry.click();
  await new Promise(setImmediate);
  assert.ok(recovery.hidden);
  failControl(new Error("Late response"));
  finish({ ...raw.state, peers: [] });
  await new Promise(setImmediate);
  assert.equal(message.textContent, "");
  assert.ok(recovery.hidden);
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
    assert.equal(pending.textContent, "Sharing (1)");
    assert.equal(pending.getAttribute("aria-label"), "Sharing (1) · Review pending transfer");
    const another = { ...t, offer: "8".repeat(32) };
    env.ipc.emit(env.ipc.EVENTS.state, { ...env.raw.state, transfers: [t, another] });
    assert.equal(pending.textContent, "Sharing (2)");
    assert.equal(pending.getAttribute("aria-label"), "Sharing (2) · Review pending transfers");
    env.ipc.emit(env.ipc.EVENTS.state, { ...env.raw.state, transfers: [t] });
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
    assert.equal(summary(), "Broadcasting to 1 computer");
    send({ focus: { mode: "local" }, clipboard: { status: "unconfirmed" } });
    assert.ok(session.hidden);
    assert.match(doc.querySelector("[data-clip-status]").textContent, /not confirmed.*before sending again/);
  } finally { shell.stop(); }
});

test("Bluetooth shortcuts preserve consent and focus even when a radio failed to start", async t => {
  const { env, shell, doc, visible } = await boot();
  t.after(() => { shell.stop(); env.state.reset(); });
  const s = structuredClone(env.raw.state);
  s.backends = { session:"windows", ble:false, radio:null, caps:[] };
  s.support = [{os:"windows", route:"ble", feature:"file_transfer", status:"pending-validation"}];
  const render = on => {
    s.settings.experimental.ble = on;
    s.settings_rev = (s.settings_rev ?? 0) + 1;
    env.ipc.emit(env.ipc.EVENTS.state, structuredClone(s));
  };
  render(false);
  const toggle = doc.querySelector('[data-field="exp_ble"]');
  const scan = doc.querySelector('[data-action="ble-scan"]');
  const setup = doc.querySelector('[data-action="bluetooth-settings"]');
  const link = doc.querySelector('[data-action="open-bluetooth"]');
  for (const node of [toggle, scan, setup]) node.focus = () => { doc.activeElement = node; };
  shell.ctx.show("connect", { bluetooth:true });
  assert.ok(!setup.hidden && doc.activeElement === setup);
  setup.click();
  assert.ok(visible("settings") && doc.activeElement === toggle && !toggle.checked);
  toggle.checked = true;
  toggle.dispatch("change");
  assert.ok(link.hidden, "not before the change is saved");
  render(true);
  assert.ok(!link.hidden);
  link.click();
  assert.ok(visible("connect") && doc.activeElement === scan);
  s.peers[0] = { ...s.peers[0], online: true, route: { kind: "ble" } };
  render(true);
  assert.match(doc.querySelector('[data-role="ble-hint"]').textContent, /Turning this off disconnects the computer/);
  // Turning Bluetooth on is the only write. It never starts a search by itself.
  assert.deepEqual(env.ipc.calls().filter(c => ["settings_set","ble_browse","app_relaunch"].includes(c.cmd)).map(c => c.args),
    [{ patch: { exp_ble: { before: false, after: true } } }]);
});

test("Bluetooth startup failure leads to an explicit retry and clears on recovery", async t => {
  const { env, shell, doc, visible } = await boot();
  t.after(() => { shell.stop(); env.state.reset(); });
  const s = structuredClone(env.raw.state);
  s.backends = { session: "windows", ble: false, radio: null, caps: [] };
  s.settings.experimental.ble = true;
  s.support = [{ os: "windows", route: "ble", feature: "file_transfer", status: "pending-validation" }];
  const update = () => env.ipc.emit(env.ipc.EVENTS.state, structuredClone(s));
  const failure = () => env.ipc.emit(env.ipc.EVENTS.notice, { code: "ble", message: "Bluetooth could not start." });
  const notice = doc.querySelector("[data-notice]");
  const scan = doc.querySelector('[data-action="ble-scan"]');
  scan.focus = () => { doc.activeElement = scan; };
  update();
  const pending = notice.textContent;
  assert.match(pending, /Resolve file names/);
  failure();
  notice.querySelector('[data-action="notice-open"]').click();
  assert.ok(visible("connect") && doc.activeElement === scan);
  assert.equal(env.ipc.calls().filter(c => c.cmd === "ble_browse").length, 0);
  failure();
  assert.match(notice.textContent, /could not start/);
  s.backends.radio = { scan: "idle", advertising: "idle" };
  update();
  assert.equal(notice.textContent, pending);
  failure();
  assert.equal(notice.textContent, pending);
});

test("pending actions survive temporary messages and can be reviewed independently", async t => {
  const { shell, doc, visible } = await boot(undefined, { noTransfers: true });
  t.after(() => shell.stop());
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const notice = doc.querySelector("[data-notice]");
  const action = name => notice.querySelector(`[data-action="notice-${name}"]`);
  shell.ctx.notify("Network changed", { panel: "settings", network: true, label: "Check port" });
  shell.ctx.notify("Input stopped", { panel: "settings", capture: true, label: "Input settings" });
  shell.ctx.notify("Busy");
  assert.equal(notice.textContent, "Busy");
  assert.match(action("next").getAttribute("aria-label"), /3/);
  notice.dispatch("pointerenter");
  t.mock.timers.tick(12000);
  assert.equal(notice.textContent, "Busy");
  notice.dispatch("pointerleave");
  t.mock.timers.tick(6000);
  assert.equal(notice.textContent, "Input stopped");
  action("next").click();
  assert.equal(notice.textContent, "Network changed");
  action("open").click();
  assert.ok(visible("settings"));
  assert.equal(notice.textContent, "Input stopped");
  assert.ok(!action("next"));
  action("dismiss").click();
  assert.equal(notice.textContent, "");
});

test("the focused notice stays put and hidden notices retire after recovery", async t => {
  const { shell, doc, env } = await boot(undefined, { noTransfers: true });
  t.after(() => shell.stop());
  const s = structuredClone(env.raw.state);
  s.settings.experimental.ble = true;
  s.backends = { session: "windows", ble: false, radio: null, caps: [] };
  const update = () => env.ipc.emit(env.ipc.EVENTS.state, structuredClone(s));
  const failed = () => env.ipc.emit(env.ipc.EVENTS.notice, { code: "ble", message: "Check Bluetooth" });
  update();
  const notice = doc.querySelector("[data-notice]");
  shell.ctx.notify("Review files", { panel: "transfer", review: true });
  const open = notice.querySelector('[data-action="notice-open"]');
  doc.activeElement = open;
  notice.dispatch("focusin", { target: open });
  failed();
  failed();
  assert.equal(notice.textContent, "Review files");
  assert.ok(open === notice.querySelector('[data-action="notice-open"]'));
  const next = notice.querySelector('[data-action="notice-next"]');
  assert.equal(next.textContent, "Next (2)");
  assert.equal(next.getAttribute("aria-label"), "Next (2) · Cycle notifications");
  s.backends.radio = { scan: "idle", advertising: "idle" };
  update();
  assert.ok(!notice.querySelector('[data-action="notice-next"]'));
  open.click();
  assert.equal(notice.textContent, "");
});

test("startup exposes a working workspace or explicit state recovery before enabling navigation", async () => {
  const app = await import(pathToFileURL(path.join(UI_DIR, "app.js")).href);
  for (const failure of [false, true]) {
    const env = await setupFake();
    let entered;
    const read = new Promise(r => { entered = r; });
    let resolve;
    const pending = new Promise(r => { resolve = r; });
    env.ipc.useFake({ ...env.fake, handlers: { ...env.fake.handlers, app_state: () => {
      entered();
      return pending;
    } } });
    const doc = createDocument(["home"]);
    const body = doc.querySelector("body");
    const sidebar = doc.querySelector("[data-sidebar]");
    const startup = doc.createElement("div");
    const recovery = doc.createElement("div");
    body.setAttribute("data-starting", "");
    sidebar.setAttribute("inert", "");
    startup.setAttribute("data-startup", "");
    recovery.setAttribute("data-state-recovery", "");
    recovery.hidden = true;
    body.append(startup, recovery);
    const opened = app.start(doc);
    await read;
    assert.ok(!startup.hidden && sidebar.hasAttribute("inert"));
    resolve(failure ? null : env.raw.state);
    const shell = await opened;
    try {
      assert.ok(startup.hidden && !body.hasAttribute("data-starting"));
      assert.ok(!sidebar.hasAttribute("inert"));
      assert.equal(recovery.hidden, !failure);
    } finally { shell.stop(); }
  }
});

test("a broken panel has a reload action and does not disable the rest of the workspace", async t => {
  await setupFake();
  const app = await import(pathToFileURL(path.join(UI_DIR, "app.js")).href);
  const doc = createDocument(["home","devices"]);
  const home = doc.querySelector('[data-panel="home"]');
  home.setAttribute("aria-label", "Workspace");
  const replace = home.replaceChildren.bind(home);
  home.replaceChildren = () => { home.replaceChildren = replace; throw Error("internal detail"); };
  const shell = await app.start(doc);
  t.after(() => shell.stop());
  const error = home.querySelector('[aria-live="assertive"]');
  assert.match(error.textContent, /Could not open Workspace/);
  assert.doesNotMatch(error.textContent, /internal detail/);
  assert.equal(home.querySelector("[data-reload-panel]").getAttribute("href"), "index.html");
  assert.ok(shell.show("devices") && !doc.querySelector('[data-panel="devices"]').hidden);
});

test("a focused warning updates once and never returns after recovery", async t => {
  const { shell, doc, env } = await boot(undefined, { noTransfers: true });
  t.after(() => shell.stop());
  const s = structuredClone(env.raw.state);
  s.settings.experimental.ble = true;
  s.backends = { session: "windows", ble: false, radio: null, caps: [] };
  const update = () => env.ipc.emit(env.ipc.EVENTS.state, structuredClone(s));
  const failed = message => env.ipc.emit(env.ipc.EVENTS.notice, { code: "ble", message });
  update();
  const notice = doc.querySelector("[data-notice]");
  failed("Bluetooth is off");
  const open = notice.querySelector('[data-action="notice-open"]');
  doc.activeElement = open;
  notice.dispatch("focusin", { target: open });
  failed("Bluetooth permission denied");
  assert.equal(notice.textContent, "Bluetooth permission denied");
  assert.ok(!notice.querySelector('[data-action="notice-next"]'));
  assert.ok(doc.activeElement === open && open === notice.querySelector('[data-action="notice-open"]'));
  s.backends.radio = { scan: "idle", advertising: "idle" };
  update();
  assert.equal(notice.textContent, "");
});

test("profile recovery keeps a separate review shortcut for each affected panel", async t => {
  const { shell, doc, env, visible } = await boot(undefined, { noTransfers: true });
  t.after(() => shell.stop());
  const items = [
    ["profile_layout", "Screen arrangement recovered.", "layout", "Review layout"],
    ["profile_devices", "Some computers could not be loaded.", "devices", "Open Devices"],
    ["profile_settings", "Automatic sharing paused.", "settings", "Review settings"],
  ];
  for (const [code, message] of items) env.ipc.emit("tetituts://notice", { code, message });
  const notice = doc.querySelector("[data-notice]");
  assert.match(notice.querySelector('[data-action="notice-next"]')?.getAttribute("aria-label") ?? "", /3/);
  for (const [, message, panel, label] of items.reverse()) {
    assert.equal(notice.textContent, message);
    const open = notice.querySelector('[data-action="notice-open"]');
    assert.equal(open.textContent, label);
    open.click();
    assert.ok(visible(panel));
  }
  assert.equal(notice.textContent, "");
});

test("a startup error opens the sign-in retry and automatic recovery clears the action", async t => {
  const { shell, doc, env } = await boot(undefined, { noTransfers: true });
  t.after(() => shell.stop());
  const retry = doc.querySelector('[data-action="retry-autostart"]');
  retry.focus = () => { doc.activeElement = retry; };
  const status = code => env.ipc.emit("tetituts://notice", { code, message: "Review launch at sign-in." });
  status("autostart_failed");
  const open = doc.querySelector('[data-action="notice-open"]');
  assert.equal(open.textContent, "Review sign-in");
  open.click();
  assert.ok(doc.activeElement === retry);
  assert.ok(!retry.hidden);
  status("autostart_restored");
  assert.ok(retry.hidden);
  assert.equal(env.ipc.calls().filter(c => ["retry_autostart", "settings_set"].includes(c.cmd)).length, 0);
});

test("unusable destination and reset shortcut notices lead to their settings without applying a change", async t => {
  const { shell, doc, env } = await boot(undefined, { noTransfers: true });
  t.after(() => shell.stop());
  for (const [code, selector] of [
    ["folder_penerimaan", '[data-action="pick-dir"]'],
    ["shortcut_reset", '[data-action="record-shortcut"]'],
  ]) {
    const target = doc.querySelector(selector);
    target.focus = () => { doc.activeElement = target; };
    env.ipc.emit("tetituts://notice", { code, message: "Review this setting." });
    doc.querySelector('[data-action="notice-open"]').click();
    assert.ok(doc.activeElement === target);
    if (code === "shortcut_reset") assert.ok(target.closest("details").open);
  }
  assert.equal(env.ipc.calls().filter(c => ["pick_receive_dir", "settings_set"].includes(c.cmd)).length, 0);
});

test("restart checks include drafts outside the current view and an unsent selection", async t => {
  const { shell, doc, env, visible } = await boot(undefined, { noTransfers: true });
  t.after(() => shell.stop());
  const restart = () => shell.ctx.ipc.invoke("app_relaunch", {});
  const install = () => shell.ctx.ipc.invoke("app_update_install", { version: "0.1.5" });
  const commands = () => env.ipc.calls().filter(c => ["app_relaunch", "app_update_install"].includes(c.cmd));
  const settings = doc.querySelector('[data-panel="settings"]');
  const name = settings.querySelector('[data-field="name"]');
  name.value = "My new computer";
  name.dispatch("input");
  await assert.rejects(restart, /save or cancel/i);
  settings.querySelector('[data-action="cancel-name"]').click();
  const layout = doc.querySelector('[data-panel="layout"]');
  shell.ctx.show("layout");
  layout.querySelector("[data-monitor]").dispatch("keydown", { key: "ArrowDown", shiftKey: true, preventDefault() {} });
  shell.ctx.show("settings");
  await assert.rejects(install, /layout/i);
  const open = () => doc.querySelector('[data-action="notice-open"]').click();
  open();
  assert.ok(visible("layout"));
  layout.querySelector('[data-action="cancel"]').click();
  env.ipc.emit("tauri://drag-drop", { paths: ["/tmp/photo.jpg"] });
  shell.ctx.show("settings");
  await assert.rejects(restart, /selection/i);
  open();
  assert.ok(visible("transfer"));
  doc.querySelector('[data-fk="send|clear"]').click();
  assert.equal(commands().length, 0);
  await restart().catch(() => {});
  assert.deepEqual(commands().map(c => c.cmd), ["app_relaunch"]);
});

test("an automatic update waits for approval once the user starts working", async () => {
  for (const active of [false, true]) {
    const env = await setupFake();
    const app = await import(pathToFileURL(path.join(UI_DIR, "app.js")).href);
    const doc = createDocument(["home", "settings"]);
    doc.defaultView = { navigator: { platform: "Win32" }, localStorage: { getItem: () => "true" } };
    let release;
    const check = new Promise(resolve => { release = resolve; });
    env.ipc.useFake({ ...env.fake, handlers: {
      ...env.fake.handlers,
      app_update_info: () => ({ version: "1", enabled: true }),
      app_update_check: () => check,
      app_update_install: () => { throw Error("test install"); },
    } });
    const shell = await app.start(doc);
    try {
      if (active) doc.dispatch("keydown", { key: "Tab" });
      release("2");
      await new Promise(resolve => setImmediate(resolve));
      const installs = () => env.ipc.calls().filter(c => c.cmd === "app_update_install").length;
      assert.equal(installs(), active ? 0 : 1);
      if (active) {
        const button = doc.querySelector('[data-action="app-update"]');
        assert.match(button.textContent, /Install version 2/);
        button.click();
        await new Promise(resolve => setImmediate(resolve));
        assert.equal(installs(), 1);
      }
    } finally { shell.stop(); }
  }
});

test("a failed restart unlocks hidden editors without queuing another command or a file drop", async t => {
  const raw = readRawFixtures();
  raw.state.transfers = [];
  const env = await setupFake(raw);
  const app = await import(pathToFileURL(path.join(UI_DIR, "app.js")).href);
  const doc = createDocument();
  let fail;
  env.ipc.useFake({ ...env.fake, handlers: { ...env.fake.handlers, app_update_install: () => new Promise((resolve, reject) => { fail = reject; }) } });
  const shell = await app.start(doc);
  t.after(() => shell.stop());
  shell.ctx.show("settings");
  const blocked = panel => doc.querySelector(`[data-panel="${panel}"]`).hasAttribute("inert");
  const request = shell.ctx.ipc.invoke("app_update_install", { version: "2" });
  assert.ok(blocked("layout") && blocked("transfer"));
  assert.ok(!blocked("home") && !blocked("settings"));
  await assert.rejects(shell.ctx.ipc.invoke("app_relaunch", {}), /already in progress/);
  shell.ctx.chooseFiles();
  env.ipc.emit("tauri://drag-drop", { paths: ["/tmp/late.pdf"] });
  assert.ok(doc.querySelector("[data-send-review]").hidden);
  assert.ok(!env.ipc.calls().some(c => ["pick_send_files", "app_relaunch"].includes(c.cmd)));
  fail(Error("network unavailable"));
  await assert.rejects(request, /network unavailable/);
  assert.ok(!blocked("layout") && !blocked("transfer"));
  env.ipc.emit("tauri://drag-drop", { paths: ["/tmp/retry.pdf"] });
  assert.ok(!doc.querySelector("[data-send-review]").hidden);
});

for (const channel of ["event", "snapshot"]) {
  for (const [transport, name] of [["ip", "Linux Laptop"], ["ble", "Phone"]]) {
    for (const later of [false, true]) {
      test("a dial before the first code keeps its own outcome " + [transport, channel, later].join(" "), async t => {
        const { doc, devices, shell, snapshot, emit, peer, calls } = await pairingWorkspace(t, null, {
          firstUse: true, commands: { pair_with: () => ({ attempt: 111 }), pairing_confirm() {} },
        });
        dialCandidate(doc, shell, name);
        await new Promise(setImmediate);
        assert.equal(calls.find(c => c.cmd === "pair_with").args.endpoint.type, transport);
        const outgoing_status = { attempt: 111, status: "active" };
        snapshot({ outgoing_status });
        shell.show("home", true);
        const view = { awaiting_decision: true, ...liveComparison(112, true) };
        deliverComparison(emit, { ...peer, name: "Other computer", code: "212349" }, 112, true);
        snapshot({ ...view, outgoing_status });
        await new Promise(setImmediate);
        const dialog = devices.querySelector('[role="dialog"]');
        const focus = doc.activeElement;
        const note = () => visiblePairingText(devices.querySelector("[data-earlier-pairing]")).trim();
        const reject = () => {
          dialog.querySelector('[data-action="pair-reject"]').click();
          emit({ type: "pairing_result", attempt: 112, ok: false, why: "rejected" });
        };
        if (later) reject();
        const problem = { type: "pairing_result", attempt: 111, ok: false, why: "connection_timeout" };
        emit({ ...problem, attempt: 110 });
        assert.equal(note(), "");
        if (channel === "event") emit(problem);
        else snapshot({ ...(!later && view), outgoing_status: { attempt: 111, status: problem.why } });
        await new Promise(setImmediate);
        if (!later) {
          assert.equal(doc.activeElement, focus);
          assert.equal(devices.querySelector('[role="dialog"]'), dialog);
          assert.equal(dialog.querySelector('[data-field="code"]').textContent, "212349");
          assert.match(visiblePairingText(dialog.querySelector("[data-earlier-pairing]")), /timed out before a code/);
          assert.doesNotMatch(devices.querySelector("[data-device-status]").textContent, /Pairing with|Sending/);
          reject();
        }
        await new Promise(setImmediate);
        const text = note();
        assert.match(text, /timed out before a code/);
        assert.match(text, new RegExp(name));
        assert.doesNotMatch(text, /212349|Other computer|AA:BB/);
        emit({ ...problem, why: "rejected" });
        assert.equal(note(), text);
        assert.match(devices.querySelector("[data-device-status]").textContent, /declined/i);
        assert.deepEqual(calls.filter(c => c.cmd === "pairing_confirm").map(c => [c.args.attempt, c.args.accept]),
          [[112, false]]);
        assert.equal(calls.filter(c => c.cmd === "pair_with").length, 1);
      });
    }
  }

  for (const changed of [false, true]) {
    test("a displaced re-pair compares the approved permissions " + channel + " changed " + changed, async t => {
      const known = { ...readRawFixtures().state.peers[0], id: "b".repeat(64), name: "Office PC", my_perms: {} };
      const { doc, devices, shell, snapshot, emit, peer, calls } = await pairingWorkspace(t, null, {
        peers: [known], commands: { pair_with: () => ({ attempt: 115 }), pairing_confirm() {} },
      });
      dialCandidate(doc, shell);
      await new Promise(setImmediate);
      deliverComparison(emit, { ...peer, name: known.name }, 115, false);
      const outgoing_status = { attempt: 115, status: "active" };
      snapshot({ awaiting_decision: true, ...liveComparison(115, false), outgoing_status });
      matched(devices);
      if (changed) {
        const box = devices.querySelector('[data-dperm="files_receive"]');
        box.checked = true;
        box.dispatch("change");
      }
      approve(devices);
      await new Promise(setImmediate);
      const answer = calls.find(c => c.cmd === "pairing_confirm").args;
      assert.equal(answer.perms.files_receive, changed);
      devices.querySelector('[data-action="pair-close"]').click();
      emit({ ...peer, name: "Other computer", attempt: 116, initiator: false,
        fingerprint: "c".repeat(64), supports_requests: true });
      emit({ type: "pairing_review", attempt: 116, request: { files: true } });
      const view = { awaiting_decision: true, ...liveComparison(116, true) };
      snapshot({ ...view, outgoing_status });
      const done = { attempt: 115, status: "paired" };
      if (channel === "event") emit({ type: "pairing_result", attempt: 115, ok: true, peer: known.id });
      else snapshot({ ...view, outgoing_status: done });
      devices.querySelector('[data-action="pair-reject"]').click();
      emit({ type: "pairing_result", attempt: 116, ok: false, why: "rejected" });
      snapshot({ outgoing_status: done });
      await new Promise(setImmediate);
      const followup = () => visiblePairingText(devices.querySelector('[data-section="after-pairing"]'));
      if (changed) {
        assert.match(followup(), /Checking access/);
        known.my_perms = { ...answer.perms };
        snapshot({ outgoing_status: done });
      }
      shell.show("home", true);
      shell.show("devices", true);
      assert.doesNotMatch(followup(), /Checking permissions|Other computer/);
      assert.match(followup(), /Connected to Office PC/);
      assert.deepEqual(calls.filter(c => c.cmd === "pairing_confirm").map(c => [c.args.attempt, c.args.accept]),
        [[115, true], [116, false]]);
    });
  }
}

for (const result of ["missing reply", "command failed", "malformed reply", "early result", "early result then snapshot"]) {
  test("a stale dial response cannot take over a receiving decision " + result, async t => {
    let resolve, reject;
    const pending = new Promise((yes, no) => { resolve = yes; reject = no; });
    const { doc, devices, shell, emit, peer, calls, snapshot } = await pairingWorkspace(t, null, {
      firstUse: true, commands: { pair_with: () => pending, pairing_confirm() {} },
    });
    t.mock.timers.enable({ apis: ["setTimeout"] });
    dialCandidate(doc, shell);
    await new Promise(setImmediate);
    deliverComparison(emit, peer, 122, true);
    await new Promise(setImmediate);
    const early = result.startsWith("early");
    if (early) emit({ type: "pairing_result", attempt: 121, ok: false, why: "connection_timeout" });
    devices.querySelector('[data-action="pair-reject"]').click();
    emit({ type: "pairing_result", attempt: 122, ok: false, why: "rejected" });
    if (result === "command failed") reject(new Error("private stale command"));
    else if (result === "malformed reply") resolve({ attempt: -1 });
    else if (result === "early result") resolve({ attempt: 121 });
    else if (result === "early result then snapshot") snapshot({ outgoing_status: { attempt: 121, status: "active" } });
    await new Promise(setImmediate);
    t.mock.timers.tick(5001);
    await new Promise(setImmediate);
    const notice = () => visiblePairingText(devices.querySelector("[data-earlier-pairing]"));
    const status = () => devices.querySelector("[data-device-status]").textContent;
    assert.match(status(), /declined/);
    assert.match(notice(), early ? /timed out before a code/ : /not confirmed/);
    assert.doesNotMatch(notice() + status(), /private|482913/);
    const text = notice();
    resolve({ attempt: 121 });
    await new Promise(setImmediate);
    assert.equal(notice(), text);
    assert.match(status(), /declined/);
    assert.equal(calls.filter(c => c.cmd === "pairing_confirm").length, 1);
    assert.equal(calls.filter(c => c.cmd === "pair_with").length, 1);
  });
}

for (const source of ["list", "address"]) {
  for (const mode of ["late result", "read unavailable", "still active", "event wins", "code wins"]) {
    test("an unanswered outgoing connection checks status without replay " + source + " " + mode, async t => {
      let reads = 0, release, armed = false;
      const final = { outgoing_status: { attempt: 125, status: "connection_timeout" } };
      const active = { outgoing_status: { attempt: 125, status: "active" } };
      const { doc, devices, shell, calls, snapshot, emit, peer } = await pairingWorkspace(t, null, {
        firstUse: true, commands: { pair_with: () => ({ attempt: 125 }) },
        readState(state) {
          if (!armed) return state;
          reads++;
          if (reads === 1) {
            if (mode === "read unavailable") throw new Error("offline");
            if (mode === "still active") return { ...state, pairing: active };
            if (mode.endsWith("wins")) return new Promise(resolve => { release = () => resolve({ ...state, pairing: final }); });
          }
          return { ...state, pairing: final };
        },
      });
      t.mock.timers.enable({ apis: ["setTimeout"] });
      if (source === "address") dialFromNetwork(doc, shell);
      else dialCandidate(doc, shell);
      await new Promise(setImmediate);
      assert.equal(calls.filter(c => c.cmd === "pair_with").length, 1);
      armed = true;
      if (mode !== "late result") snapshot(active);
      const root = doc.querySelector('[data-panel="connect"]');
      const check = () => root.querySelector('[data-action="check-pairing-status"]');
      t.mock.timers.tick(24999);
      await new Promise(setImmediate);
      assert.equal(reads, 0);
      t.mock.timers.tick(1);
      await new Promise(setImmediate);
      assert.equal(reads, 1);
      if (mode === "read unavailable" || mode === "still active") {
        assert.ok(check() && !check().closest("[hidden]"));
        assert.match(visiblePairingText(root), /Check pairing status/);
        check().focus();
        check().click();
        check().click();
        await new Promise(setImmediate);
        assert.equal(reads, 2);
      } else if (mode.endsWith("wins")) {
        if (mode === "event wins") {
          emit({ type: "pairing_result", attempt: 125, ok: false, why: "rejected" });
        } else {
          deliverComparison(emit, peer, 125, false);
          snapshot({ ...active, awaiting_decision: true, ...liveComparison(125, false) });
        }
        release();
        await new Promise(setImmediate);
      }
      if (mode === "code wins") {
        assert.equal(devices.querySelector('[role="dialog"]')?.getAttribute("data-attempt"), "125");
        assert.doesNotMatch(visiblePairingText(devices), /timed out before a code/);
      } else {
        assert.match(visiblePairingText(root), mode === "event wins" ? /declined/ : /timed out before a code/);
        assert.ok(!root.querySelector('[data-action="pair"]').hasAttribute("aria-disabled"));
      }
      assert.ok(!check() || check().closest("[hidden]"));
      const done = reads;
      t.mock.timers.tick(60000);
      await new Promise(setImmediate);
      assert.equal(reads, done);
      assert.equal(calls.filter(c => c.cmd === "pair_with").length, 1);
      assert.equal(calls.filter(c => c.cmd === "pairing_confirm").length, 0);
    });
  }
}

for (const outcome of ["read", "event", "moved", "changed tab"]) {
  test("Connect a computer keeps a visible focus after checking pairing with a saved device " + outcome, async t => {
    let armed = false, reads = 0, finish;
    const attempt = 126;
    const final = { outgoing_status: { attempt, status: "connection_timeout" } };
    const { doc, devices, shell, calls, snapshot, emit } = await pairingWorkspace(t, null, {
      commands: { pair_with: () => ({ attempt }) },
      readState(state) {
        if (!armed) return state;
        if (++reads === 1) throw new Error("offline");
        return new Promise(resolve => { finish = () => resolve({ ...state, pairing: final }); });
      },
    });
    t.mock.timers.enable({ apis: ["setTimeout"] });
    dialCandidate(doc, shell);
    await new Promise(setImmediate);
    assert.equal(calls.filter(c => c.cmd === "pair_with").length, 1);
    armed = true;
    snapshot({ outgoing_status: { attempt, status: "active" } });
    const root = doc.querySelector('[data-panel="connect"]');
    t.mock.timers.tick(25000);
    await new Promise(setImmediate);
    const check = root.querySelector('[data-action="check-pairing-status"]');
    assert.ok(!check.closest("[hidden]"));
    check.focus();
    check.click();
    await new Promise(setImmediate);
    assert.equal(reads, 2);
    if (outcome === "moved") root.querySelector('[data-field="host"]').focus();
    if (outcome === "changed tab") {
      shell.show("devices", true);
      devices.querySelector('[id="dev-h-peers"]').focus();
    }
    const target = doc.activeElement;
    if (outcome === "event") emit({ type: "pairing_result", attempt, ok: false, why: "connection_timeout" });
    finish();
    await new Promise(setImmediate);
    assert.ok(check.closest("[hidden]"));
    if (outcome === "moved" || outcome === "changed tab") assert.equal(doc.activeElement, target);
    else {
      assert.equal(doc.activeElement.tagName, "H2");
      assert.ok(root.contains(doc.activeElement) && !doc.activeElement.closest("[hidden]"));
    }
    assert.equal(reads, 2);
    assert.equal(calls.filter(c => c.cmd === "pair_with").length, 1);
    assert.equal(calls.filter(c => c.cmd === "pairing_confirm").length, 0);
  });
}

test("Expiring the last compact transfer shortcut returns focus to the panel picker", async t => {
  const { env, shell, doc, visible } = await boot();
  t.after(() => shell.stop());
  const picker = doc.querySelector("[data-panel-picker]");
  const pending = doc.querySelector("[data-pending-files]");
  picker.focus = () => { doc.activeElement = picker; };
  const offer = { ...env.raw.state.transfers[0], direction: "receive", state: { type: "offered" } };
  const emit = transfers => env.ipc.emit(env.ipc.EVENTS.state, { ...env.raw.state, transfers });
  emit([offer]);
  doc.activeElement = pending;
  emit([offer, { ...offer, offer: "1".repeat(32) }]);
  emit([offer]);
  assert.ok(doc.activeElement === pending);
  emit([]);
  assert.ok(pending.hidden);
  assert.ok(doc.activeElement === picker);
  assert.ok(visible("home"));
  assert.ok(!env.ipc.calls().some(c => c.cmd === "transfer_answer"));
  const field = doc.createElement("input");
  doc.activeElement = field;
  emit([offer]);
  emit([]);
  assert.ok(doc.activeElement === field);
});

for (const name of ["settings", "onboarding"]) {
  test(`Resolving system permissions keeps an active view and a keyboard destination in ${name}`, async t => {
    const { env, shell, doc, visible } = await boot(undefined, { noTransfers: true });
    t.after(() => shell.stop());
    const view = key => doc.querySelector(`[data-view="${key}"]`);
    const permissions = view("onboarding");
    const state = {
      ...env.raw.state, backends: { session: "wayland", wayland: true },
      os_permissions: { listen_events: "granted", post_events: "granted" },
    };
    const emit = capture => env.ipc.emit(env.ipc.EVENTS.state, { ...state, capture });
    emit("permission_denied");
    doc.querySelector('[data-nav="settings"]').click();
    assert.ok(!permissions.hidden);
    view(name).click();
    const selected = view(name);
    selected.focus = () => { doc.activeElement = selected; };
    doc.activeElement = permissions;
    emit("running");
    assert.ok(visible(name));
    assert.ok(!selected.hidden);
    assert.equal(selected.getAttribute("aria-current"), "page");
    assert.ok(doc.activeElement === selected);
    if (name === "onboarding") {
      permissions.click();
      assert.ok(visible(name));
      view("settings").click();
    }
    assert.ok(permissions.hidden);
    const field = doc.createElement("input");
    doc.activeElement = field;
    emit("permission_denied");
    assert.ok(!permissions.hidden);
    emit("running");
    assert.ok(permissions.hidden);
    assert.ok(doc.activeElement === field);
  });
}

test("Responsive navigation hands off focus without opening another panel", async () => {
  const { doc, shell, visible } = await boot();
  const sidebar = doc.querySelector("[data-sidebar]");
  const picker = doc.querySelector("[data-panel-picker]");
  const pending = doc.querySelector("[data-pending-files]");
  const home = doc.querySelector('[data-nav="home"]');
  const sharing = doc.querySelector('[data-nav="transfer"]');
  const settings = doc.querySelector('[data-nav="settings"]');
  let compact = false;
  for (const node of [picker, pending, home, sharing, settings]) {
    node.focus = () => { doc.activeElement = node; };
    node.getClientRects = () => compact === [picker, pending].includes(node) ? [{}] : [];
  }
  const lost = (target, relatedTarget = null) => {
    doc.activeElement = relatedTarget ?? doc.querySelector("body");
    sidebar.dispatch("focusout", { target, relatedTarget });
  };
  try {
    compact = true;
    lost(settings);
    assert.ok(doc.activeElement === picker);
    assert.equal(picker.value, "home");
    compact = false;
    lost(picker);
    assert.ok(doc.activeElement === home);
    lost(pending);
    assert.ok(doc.activeElement === sharing);
    assert.ok(visible("home"));
    const field = doc.createElement("input");
    lost(picker, field);
    assert.ok(doc.activeElement === field);
    lost(settings);
    assert.ok(doc.activeElement === doc.querySelector("body"));
    doc.hasFocus = () => false;
    lost(picker);
    assert.ok(doc.activeElement === doc.querySelector("body"));
  } finally {
    shell.stop();
  }
  doc.hasFocus = () => true;
  lost(picker);
  assert.ok(doc.activeElement === doc.querySelector("body"));
});
