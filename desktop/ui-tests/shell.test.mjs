import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { PANELS, UI_DIR, FIXTURES_DIR, createDocument, readRawFixtures, mountPanel, setupFake, lib } from "./harness.mjs";

function walk(dir, out = []) {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) { if (e.name !== "legacy") walk(p, out); } else out.push(p);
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

test("harness membaca semua 16 berkas fixtures/ipc", () => {
  const files = fs.readdirSync(FIXTURES_DIR).filter((f) => f.endsWith(".json"));
  assert.equal(files.length, 16);
  const raw = readRawFixtures();
  assert.ok(raw.state);
  assert.equal(Object.keys(raw.events).length, 15);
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

test("shell.html: tepat satu section per panel, memuat app.js modul", () => {
  const html = fs.readFileSync(path.join(UI_DIR, "shell.html"), "utf8");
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
  const shell = await app.start(doc);
  assert.deepEqual(Object.keys(shell.mounted).sort(), [...PANELS].sort());
  // navigasi
  doc.querySelector('[data-nav="settings"]').click();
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
