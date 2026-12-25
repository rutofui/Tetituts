import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { UI_DIR, Element, createDocument, lib, mountPanel, setupFake } from "./harness.mjs";

const connect = await import(pathToFileURL(path.join(UI_DIR, "panels", "connect.js")).href);
const { parseManual, LIMIT_MESSAGE } = connect;
const { LABEL_UNVERIFIED, LABEL_NOT_BUILT, LABEL_NOT_DONE, supportFor } = await lib("support");

const tick = () => new Promise((r) => setTimeout(r, 0));
const sec = (m, name) => m.root.querySelector(`[data-section="${name}"]`);
const txt = (el) => el?.textContent;
const cmds = (m, cmd) => m.ipc.calls().filter((c) => c.cmd === cmd);
// Successful identity claims need all four native steps in order.
// A transport-only reply can still describe reachability.
const pairedSteps = () => ["resolve", "tcp", "tls", "trust"].map(name =>
  ({ name, status: "ok", detail: "", elapsed_ms: 1 }));

function sendDiagnosis(m, event) {
  const request_id = cmds(m, "diagnose").at(-1)?.args.request_id;
  m.ipc.emit(m.ipc.EVENTS.diagnosis, { ...event, request_id });
}
function expectCheck(m, endpoint) {
  const calls = cmds(m, "diagnose");
  const request_id = calls[0]?.args.request_id;
  assert.ok(Number.isSafeInteger(request_id) && request_id > 0);
  assert.deepEqual(calls, [{ cmd: "diagnose", args: { endpoint, request_id } }]);
}
const completePair = m => m.ipc.emit(m.ipc.EVENTS.pairing, {
  type: "pairing_result", attempt: m.raw.events.reply_attempt.attempt, ok: true,
});

/** Seperti mountPanel tetapi dengan handler invoke tambahan (useFake menyalin handlers). */
async function mountWith(handlers, ctx = { os: "macos" }) {
  const env = await setupFake();
  env.ipc.useFake({ ...env.fake, handlers: { ...env.fake.handlers, ...handlers } });
  const doc = createDocument(["connect"]);
  const root = doc.querySelector('[data-panel="connect"]');
  const panel = connect.mount(root, { ipc: env.ipc, state: env.state, on_file_drop() { return () => {}; }, notify() {}, ...ctx });
  return { ...env, root, panel };
}

// Kasus bersama parser Rust, IPC desktop dan UI.
const netFixture = (name) => JSON.parse(fs.readFileSync(new URL(`../../fixtures/net/${name}.json`, import.meta.url), "utf8"));
const GRAMMAR = netFixture("manual");

test("parseManual: tabel tata bahasa routes.rs", () => {
  for (const [input, port, want] of GRAMMAR) {
    const r = parseManual(input, port);
    if (want === null) assert.equal(r.ok, false, `${input} harus ditolak`);
    else {
      assert.equal(r.ok, true, `${input}: ${r.message}`);
      assert.equal(r.canonical, want, input);
      // round-trip: bentuk kanonis diurai lagi hasilnya sama (FromStr)
      assert.equal(parseManual(want, 24832).canonical, want, `round-trip ${want}`);
    }
  }
});

test("parseManual: kode galat per varian RouteParseError", () => {
  const code = (i, p = 24832) => { const r = parseManual(i, p); assert.equal(r.ok, false, i); assert.equal(typeof r.message, "string"); assert.ok(r.message.length > 0); return r.code; };
  assert.equal(code(""), "Empty");
  assert.equal(code("host:0"), "BadPort");
  assert.equal(code("host:65536"), "BadPort");
  assert.equal(code("host:+80"), "BadPort");
  assert.equal(code("host:"), "BadPort");
  assert.equal(code("1.2.3.4:0"), "BadPort");
  assert.equal(code("[::1]:0"), "BadPort");
  assert.equal(code("1.2.3.4:99999"), "BadPort");
  assert.equal(code("host", 0), "BadPort");
  assert.equal(code("[::1]", 0), "BadPort");
  assert.equal(code("::1", 0), "BadPort");
  assert.equal(code("host", 65536), "BadPort");
  assert.equal(code("::1:24832"), "BadHost");
  assert.equal(code("999.1.1.1:80"), "BadHost");
  assert.equal(code(":80"), "BadHost");
  assert.equal(code("a b:80"), "BadHost");
  assert.equal(code(".a:80"), "BadHost");
  assert.equal(code("a..b:80"), "BadHost");
  assert.equal(code("a-:80"), "BadHost");
  assert.equal(code("-a:80"), "BadHost");
  assert.equal(code("a_b.local:80"), "BadHost");
  assert.equal(code("a..:80"), "BadHost");
  assert.equal(code(".:80"), "BadHost");
  assert.equal(code("a".repeat(64) + ":80"), "BadHost");
  assert.equal(code("a.".repeat(130) + "a:80"), "BadHost"); // > 253 byte
  assert.equal(code("fe80::1%4"), "BadHost"); // r1-6
  assert.equal(code("fe80::1%4:80"), "BadHost");
  assert.equal(code("[fe80::1%0]:80"), "BadAddress");
  assert.equal(code("[fe80::1%x]:80"), "BadAddress");
  assert.equal(code("[fe80::1%4294967296]:80"), "BadAddress");
  assert.equal(code("[host]:80"), "BadAddress");
  assert.equal(code("[::1"), "BadAddress");
  assert.equal(code("[::1]x"), "BadAddress");
  assert.equal(code("[1.2.3.4]:80"), "BadAddress");
});

test("parseManual: kanonis, host, port; IPv6, titik akhir, spasi", () => {
  assert.deepEqual(parseManual("  Mac.Tail1.ts.net.  ", 24832), { ok: true, canonical: "mac.tail1.ts.net:24832", host: "mac.tail1.ts.net", port: 24832 });
  assert.deepEqual(parseManual("[fe80::1%04]:1234", 1), { ok: true, canonical: "[fe80::1%4]:1234", host: "fe80::1%4", port: 1234 });
  assert.equal(parseManual("2001:0DB8:0:0:0:0:0:1", 80).canonical, "[2001:db8::1]:80");
  assert.equal(parseManual("[2001:db8:0:1:0:0:0:1]:9", 80).canonical, "[2001:db8:0:1::1]:9"); // run nol terpanjang
  assert.equal(parseManual("[1:0:2:3:4:5:6:7]", 80).canonical, "[1:0:2:3:4:5:6:7]:80"); // satu nol tidak dipadatkan
  assert.equal(parseManual("::", 80).canonical, "[::]:80");
  assert.equal(parseManual("::ffff:1.2.3.4", 80).canonical, "[::ffff:1.2.3.4]:80");
  assert.equal(parseManual("1:2:3:4:5:6:7:8", 80).canonical, "[1:2:3:4:5:6:7:8]:80");
  assert.equal(parseManual("1:2:3:4:5:6:7:8:9", 80).ok, false);
  assert.equal(parseManual("1::2::3", 80).ok, false);
  assert.equal(parseManual("host:00080", 1).canonical, "host:80");
  assert.equal(parseManual("host:65535", 1).canonical, "host:65535");
  assert.equal(parseManual("01.2.3.4", 80).ok, false); // nol di depan ditolak (Rust)
  assert.equal(parseManual("a.b.", 80).canonical, "a.b:80");
  assert.equal(parseManual("a.b..", 80).ok, false);
  assert.equal(parseManual("1.2.3.4.", 80).ok, false);
  assert.equal(parseManual("　host ", 80).canonical, "host:80"); // spasi Unicode dipangkas
});

// ---- formulir manual ----
test("manual: alamat tidak sah -> pesan galat, tanpa invoke", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  const man = sec(m, "manual");
  man.querySelector('[data-field="host"]').value = "a_b.local";
  for (const a of ["check", "pair"]) {
    man.querySelector(`[data-action="${a}"]`).click();
    await tick();
    assert.match(txt(m.root.querySelector('[data-role="error"]')), /Enter a valid hostname/);
  }
  const host = man.querySelector('[data-field="host"]');
  assert.equal(host.getAttribute("aria-invalid"), "true");
  host.dispatch("input");
  assert.equal(host.getAttribute("aria-invalid"), null);
  host.value = "10.0.0.2:0";
  man.querySelector('[data-action="pair"]').click();
  assert.match(txt(m.root.querySelector('[data-role="error"]')), /Enter a port from 1 to 65535/);
  host.value = "10.0.0.2:abc";
  man.querySelector('[data-action="check"]').click();
  assert.match(txt(m.root.querySelector('[data-role="error"]')), /Enter a port from 1 to 65535/);
  assert.equal(cmds(m, "diagnose").length + cmds(m, "pair_with").length, 0);
  assert.equal(man.querySelector('[data-field="port"]'), null);
  assert.equal(man.querySelector('[data-field="peer"]'), null);
});

test("manual: port bawaan 24832; Periksa koneksi mengirim STRING; Pasangkan mengirim {type:ip,value}", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  const man = sec(m, "manual");
  man.querySelector('[data-field="host"]').value = " Mac.Local ";
  man.querySelector('[data-action="check"]').click();
  await tick();
  expectCheck(m, "mac.local:24832");
  assert.equal(typeof cmds(m, "diagnose")[0].args.endpoint, "string");
  man.querySelector('[data-field="host"]').value = "fe80::1";
  man.querySelector('[data-action="pair"]').click();
  await tick();
  assert.deepEqual(cmds(m, "pair_with"), [{ cmd: "pair_with", args: { endpoint: { type: "ip", value: "[fe80::1]:24832" } } }]);
  assert.match(txt(m.root.querySelector('[data-role="status"]')), /Pairing request sent/);
  completePair(m);
  man.querySelector('[data-field="host"]').value = "10.0.0.2:8080";
  man.querySelector('[data-action="pair"]').click();
  await tick();
  assert.equal(cmds(m, "pair_with")[1].args.endpoint.value, "10.0.0.2:8080");
});

test("manual: nama host 253 byte tetap utuh saat kedua perintah menambahkan port", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  const man = sec(m, "manual");
  const host = "a.".repeat(126) + "b";
  man.querySelector('[data-field="host"]').value = host;
  for (const action of ["check", "pair"]) {
    man.querySelector(`[data-action="${action}"]`).click();
    await tick();
  }
  assert.equal(cmds(m, "diagnose")[0].args.endpoint, `${host}:24832`);
  assert.deepEqual(cmds(m, "pair_with")[0].args.endpoint, { type: "ip", value: `${host}:24832` });
});

// ---- galat invoke ----
for (const source of ["manual", "lan", "tailscale", "ble"]) {
  for (const result of ["rejected", "error"]) {
    test("holding Enter cannot pair again after " + result + " on " + source, async t => {
      const m = await mountVis({ pair_with() {
        if (result === "error") throw new Error("Command failed");
        return { attempt: 9 };
      } });
      t.after(() => m.panel.unmount());
      const state = structuredClone(m.s);
      state.candidates.push(
        { name: "Lab", addresses: ["100.64.0.9:24832"], source: "tailscale", paired_hint: false, ble_id: null },
        { name: "Lab", addresses: [], source: "ble", paired_hint: false, ble_id: "AA:BB:CC:DD:EE:FF" },
      );
      m.panel.update(state);
      const manual = sec(m, "manual");
      manual.querySelector('[data-field="host"]').value = "192.168.1.21";
      const pair = sec(m, source).querySelector('[data-action="pair"]');
      assert.ok(pair);
      const enter = repeat => {
        let prevented = false;
        pair.dispatch("keydown", { key: "Enter", repeat, preventDefault() { prevented = true; } });
        if (!prevented) pair.click(); // Simulate the button's default action.
        return prevented;
      };
      assert.equal(enter(false), false);
      await tick();
      assert.equal(cmds(m, "pair_with").length, 1);
      if (result === "rejected") m.ipc.emit(m.ipc.EVENTS.pairing,
        { type: "pairing_result", attempt: 9, ok: false, why: "rejected" });
      assert.equal(enter(true), true);
      await tick();
      assert.equal(cmds(m, "pair_with").length, 1);
      assert.equal(enter(false), false);
      await tick();
      assert.equal(cmds(m, "pair_with").length, 2);
    });
  }
}

test("galat invoke: peta code, tidak melempar", async () => {
  const m = await mountWith({ diagnose: () => { throw { code: "belum_tersedia", message: "x" }; }, pair_with: () => { throw { code: "lain", message: "pesan engine" }; } });
  const man = sec(m, "manual");
  man.querySelector('[data-field="host"]').value = "10.0.0.2";
  man.querySelector('[data-action="check"]').click();
  await tick();
  assert.match(txt(m.root.querySelector('[data-role="error"]')), /unavailable/);
  man.querySelector('[data-action="pair"]').click();
  await tick();
  assert.equal(txt(m.root.querySelector('[data-role="error"]')), "pesan engine");
  assert.equal(m.root.querySelector('[data-role="error"]').hidden, false);
});

// ---- diagnosis bertahap ----
test("diagnosis: UI memakai kode, pesan, dan saran terstruktur dari IPC", async () => {
  const m = await mountWith({ diagnose: () => ({}) });
  const failure = m.raw.events.diagnosis_failed;
  for (const step of [
    failure,
    { ...failure, code: "future_code", message: "Gagal. Coba lagi.", advice: "Periksa koneksi. Buka jaringan." },
  ]) {
    await diagStart(m);
    sendDiagnosis(m, { type: "diagnosis", endpoint: "192.168.1.20:24832", steps: [step] });
    const row = m.root.querySelector(`[data-step="${step.name}"]`);
    assert.equal(row.getAttribute("data-status"), "failed");
    assert.equal(row.getAttribute("data-code"), step.code);
    assert.equal(txt(row.querySelector('[data-role="message"]')), step.message);
    assert.equal(txt(row.querySelector('[data-role="advice"]')), step.advice);
    assert.equal(txt(role(m, "verdict-advice")), step.advice);
  }
});

test("diagnosis: detail lama dengan beberapa kalimat tetap utuh", async () => {
  const m = await mountWith({ diagnose: () => ({}) });
  await diagStart(m);
  const { name, status, detail, elapsed_ms } = m.raw.events.diagnosis_failed;
  sendDiagnosis(m, {
    type: "diagnosis", endpoint: "192.168.1.20:24832", steps: [{ name, status, detail, elapsed_ms }],
  });
  assert.equal(txt(role(m, "message")), detail);
  assert.equal(txt(role(m, "verdict-advice")), detail);
  assert.equal(role(m, "advice"), null);
});

test("diagnosis: langkah ok/skipped/nama tak dikenal tampil; event endpoint lain diabaikan", async () => {
  const m = await mountWith({ diagnose: () => ({}) }); // diagnose berhasil dimulai; hasil lewat event
  // sebelum ada permintaan: diabaikan
  sendDiagnosis(m, m.raw.events.event_diagnosis);
  assert.equal(m.root.querySelector('[data-role="diagnosis"]').hidden, true);
  const man = sec(m, "manual");
  man.querySelector('[data-field="host"]').value = "192.168.1.20";
  man.querySelector('[data-action="check"]').click();
  await tick();
  sendDiagnosis(m, { type: "diagnosis", endpoint: "10.9.9.9:1", steps: [{ name: "tcp", status: "ok", detail: "asing", elapsed_ms: 1 }] });
  assert.equal(m.root.querySelector('[data-step="tcp"]'), null);
  sendDiagnosis(m, m.raw.events.event_diagnosis); // fixture: tcp ok, tls failed, trust skipped
  assert.match(txt(role(m, "verdict")), /responded.*secure connection failed/);
  assert.equal(m.root.querySelector('[data-step="tcp"]').getAttribute("data-status"), "ok");
  assert.equal(txt(m.root.querySelector('[data-step="tcp"]').querySelector('[data-role="detail"]')).trim(), "connected");
  const tls = m.root.querySelector('[data-step="tls"]');
  assert.equal(txt(tls.querySelector('[data-role="message"]')), "unknown certificate");
  assert.equal(tls.querySelector('[data-role="advice"]'), null); // fixture lama tanpa saran terpisah
  assert.equal(m.root.querySelector('[data-step="trust"]').getAttribute("data-status"), "skipped");
  // nama langkah tak dikenal tetap tampil
  await diagStart(m);
  sendDiagnosis(m, { type: "diagnosis", endpoint: "192.168.1.20:24832", steps: [{ name: "baru", status: "ok", detail: "", elapsed_ms: 0 }] });
  assert.equal(txt(m.root.querySelector('[data-step="baru"]').querySelector('[data-role="label"]')), "baru");
  assert.equal(m.root.querySelector('[data-step="tcp"]'), null); // diganti hasil terbaru
});

// ---- label status ----
test("a route label appears only when it says something the other routes do not", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  m.panel.update(m.raw.state);
  const support = n => sec(m, n).querySelector('[data-role="support"]');
  const shared = m.root.querySelector('[data-role="common-support"]');
  // Nothing has passed yet, so a label on every route would not help anyone choose.
  for (const label of [shared, support("lan"), support("manual"), support("tailscale")]) assert.ok(label.hidden && !txt(label));
  const s = structuredClone(m.raw.state);
  const cell = (route, status) => ({ os: "macos", role: "controller", feature: "capture", route, status });
  s.support = [cell("lan", "adapter-compiled"), cell("tailscale", "not-implemented"), cell("ble", "passed")];
  m.panel.update(s);
  assert.equal(txt(support("lan")), LABEL_NOT_BUILT);
  assert.equal(txt(support("manual")), LABEL_NOT_BUILT);
  assert.equal(txt(support("tailscale")), LABEL_NOT_DONE);
  assert.equal(shared.hidden, true);
  assert.equal(shared.hasAttribute("tabindex"), false);
  assert.equal(support("lan").hidden, false);
  assert.equal(support("ble").hidden, true);
  s.support.push({ ...cell("lan", "not-implemented"), feature: "inject" });
  m.panel.update(s);
  assert.equal(txt(support("lan")), LABEL_NOT_DONE); // the least complete part wins
  // Another system has no evidence of its own. Its routes differ from the passed one.
  const w = await mountPanel("connect", { ctx: { os: "windows" } });
  w.panel.update(s);
  const label = m.root.ownerDocument && w.root.querySelector('[data-role="common-support"]');
  assert.equal(txt(label), "Not tested on this system yet");
  assert.equal(label.getAttribute("tabindex"), "0");
  assert.ok(label.getAttribute("data-tooltip").includes(LABEL_UNVERIFIED));
  assert.ok(label.getAttribute("aria-label").includes(LABEL_UNVERIFIED));
});

// sel nyata support-matrix.json dalam bentuk IPC. Pemetaan = cmd_state::ipc_status
// (dikunci tes Rust `ipc_status_keeps_not_built_and_gate_wins`).
test("desktop builds cover IP and Bluetooth on Windows, macOS, X11 and Wayland without a warning on every route", async () => {
  const json = JSON.parse(fs.readFileSync(path.join(UI_DIR, "..", "support-matrix.json"), "utf8"));
  const ipc = (e) =>
    e.code_status === "not-implemented" ? e.code_status
    : e.gate_status.startsWith("validation-passed ") ? "passed"
    : ["adapter-compiled", "not-compiled"].includes(e.code_status) ? e.code_status
    : "pending-validation";
  const support = json.map((e) => ({ os: e.os, role: e.role, feature: e.feature, route: e.route, status: ipc(e) }));
  for (const [os, session] of [["windows", "windows"], ["linux", "x11"], ["linux", "wayland"], ["macos", "macos"]]) {
    const m = await mountPanel("connect", { ctx: { os } });
    const s = structuredClone(m.raw.state);
    s.support = support;
    s.backends = { session, ble: true, radio: { scan: "idle", advertising: "active" } };
    s.settings.experimental.ble = true;
    m.panel.update(s);
    for (const label of m.root.querySelectorAll('[data-role="support"]')) assert.ok(label.hidden, session);
    for (const route of ["lan", "tailscale", "ble"]) assert.equal(supportFor(support, { os: session === "wayland" ? "linux_wayland" : os, route }), LABEL_UNVERIFIED);
    m.panel.unmount();
  }
  // Label settings.js (supportFor): drag_native belum dikerjakan tidak menular ke label rute/OS.
  assert.equal(supportFor(support, { os: "macos", route: "ble" }), LABEL_UNVERIFIED);
  assert.equal(supportFor(support, { os: "linux_wayland" }), LABEL_UNVERIFIED);
  assert.equal(supportFor(support, { os: "macos", feature: "drag_native" }), LABEL_NOT_DONE);
});

// ---- BLE ----
test("BLE: section tersembunyi kecuali experimental.ble", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  const s = structuredClone(m.raw.state);
  s.settings.experimental.ble = false;
  m.panel.update(s);
  assert.equal(sec(m, "ble").hidden, true);
  s.settings.experimental.ble = true;
  m.panel.update(s);
  assert.equal(sec(m, "ble").hidden, false);
  m.panel.update({ ...s, settings: undefined });
  assert.equal(sec(m, "ble").hidden, true);
});

// ---- LAN ----
test("LAN: lan_browse on/off; Pasangkan memakai alamat pertama; unmount melepas listener", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  assert.deepEqual(cmds(m, "lan_browse"), [{ cmd: "lan_browse", args: { on: true } }]);
  m.panel.update(m.raw.state);
  const row = sec(m, "lan").querySelector('[data-candidate="Linux Laptop"]');
  assert.ok(row);
  assert.equal(sec(m, "lan").querySelector('[data-candidate="Phone"]'), null); // BLE bukan LAN
  assert.equal(row.querySelector('[data-action="try"]'), null);
  row.querySelector('[data-action="pair"]').click();
  await tick();
  assert.deepEqual(cmds(m, "pair_with"), [{ cmd: "pair_with", args: { endpoint: { type: "ip", value: "192.168.1.31:24832" } } }]);
  completePair(m);
  // kandidat tanpa alamat: galat, tanpa invoke
  const s = structuredClone(m.raw.state);
  s.candidates = [{ name: "Kosong", addresses: [], source: "lan", paired_hint: false, ble_id: null }];
  m.panel.update(s);
  sec(m, "lan").querySelector('[data-candidate="Kosong"]').querySelector('[data-action="pair"]').click();
  await tick();
  assert.equal(cmds(m, "pair_with").length, 1);
  assert.match(txt(m.root.querySelector('[data-role="error"]')), /has no address yet/);
  // unmount
  m.panel.unmount();
  assert.deepEqual(cmds(m, "lan_browse").at(-1), { cmd: "lan_browse", args: { on: false } });
  sendDiagnosis(m, m.raw.events.event_diagnosis);
  m.panel.update(m.raw.state);
  assert.equal(m.root.children.length, 0);
  m.panel.unmount(); // aman dua kali
  assert.equal(cmds(m, "lan_browse").length, 2);
});

test("LAN: lan_browse gagal tampil di section, tidak melempar", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } }); // fixture tanpa handler lan_browse
  await tick();
  assert.match(txt(sec(m, "lan").querySelector('[data-role="lan-error"]')), /unavailable/);
});

test("LAN: setelah pencarian dicoba kembali, petunjuk tampil hingga komputer LAN ditemukan", async () => {
  let first = true;
  const m = await mountVis({ lan_browse() {
    if (first) { first = false; throw new Error("Pencarian terhenti"); }
  } });
  await tick();
  const section = sec(m, "lan");
  const empty = section.querySelector('[data-role="lan-empty"]');
  const retry = section.querySelector('[data-action="lan-retry"]');
  const otherRoutes = m.s.candidates.filter((c) => c.source !== "lan");
  m.panel.update({ ...m.s, candidates: otherRoutes });
  assert.ok(empty.closest("[hidden]"));
  assert.equal(retry.hidden, false);
  retry.click();
  await tick();
  assert.equal(empty.closest("[hidden]"), null);
  assert.match(txt(empty), /same Wi-Fi or wired network/);
  assert.match(txt(empty), /Open Connect a computer on the other one/);
  const calls = cmds(m, "lan_browse").length;
  section.querySelector('[data-action="lan-search"]').click();
  await tick();
  assert.deepEqual(cmds(m, "lan_browse").slice(calls).map(c => c.args), [{ on: true, refresh: true }]);
  m.panel.update(m.s);
  assert.ok(empty.closest("[hidden]"));
  m.panel.unmount();
});

test("a discovery error can be retried, and local addresses can be copied while incoming connections are on", async () => {
  const m = await setupFake();
  let attempts = 0;
  m.ipc.useFake({ ...m.fake, handlers: { lan_browse: ({ on }) => {
    if (on && ++attempts === 1) throw new Error("Network unavailable");
  } } });
  const doc = createDocument(["connect"]);
  const copied = [];
  doc.defaultView = { navigator: { clipboard: { writeText: async value => copied.push(value) } } };
  const root = doc.querySelector('[data-panel="connect"]');
  const shown = [];
  const panel = connect.mount(root, { ipc: m.ipc, state: m.state, os: "macos", show: (...args) => shown.push(args) });
  try {
    const s = structuredClone(m.raw.state);
    s.candidates = [];
    s.me.port = 24999;
    s.me.addresses = ["192.0.2.47", "[2001:db8::1]:24999"];
    panel.update(s);
    await tick();
    assert.match(root.querySelector('[data-role="lan-error"]').textContent, /Network unavailable/);
    const retry = root.querySelector('[data-action="lan-retry"]');
    retry.click();
    await tick();
    assert.equal(attempts, 2);
    assert.ok(retry.hidden);
    root.querySelector('[aria-label="Copy address 192.0.2.47:24999"]').click();
    root.querySelector('[aria-label="Copy address [2001:db8::1]:24999"]').click();
    await tick();
    assert.deepEqual(copied, ["192.0.2.47:24999", "[2001:db8::1]:24999"]);
    // The ID and addresses matter only when names clash or discovery fails.
    const details = root.querySelector('[data-role="local-details"]');
    assert.ok(!details.hasAttribute("open"));
    assert.equal(details.querySelector("summary").textContent, "This computer’s ID · 11111111 · Local addresses");
    assert.equal(root.querySelector('[data-role="local-id"]').textContent, s.me.id);
    // macOS hides every computer until Local Network access is allowed.
    const permission = root.querySelector('[data-action="network-permission"]');
    assert.ok(permission.hidden);
    s.os_permissions.local_network = "denied";
    panel.update({ ...s, me: { ...s.me, listening: false } });
    assert.ok(!root.querySelector('[aria-label="This computer’s LAN address"]'));
    assert.ok(!permission.closest("[hidden]"));
    permission.click();
    assert.deepEqual(shown, [["onboarding"]]);
  } finally { panel.unmount(); }
});

// ---- Tailscale ----
test("Tailscale: status klien, IP/nama diri, penjelasan, detail usulan kontrak", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  const ts = sec(m, "tailscale");
  const st = () => txt(ts.querySelector('[data-role="ts-status"]'));
  const s = structuredClone(m.raw.state);
  m.panel.update(s); // fixture: running, satu IP
  assert.equal(st(), "Tailscale is running");
  assert.match(txt(ts.querySelector('[data-role="ts-ips"]')), /100\.101\.102\.103/);
  assert.equal(ts.querySelector('[data-role="ts-name"]').hidden, true);
  assert.match(txt(ts.querySelector('[data-role="ts-explain"]')), /optional.*local network.*same tailnet/);
  s.me.tailscale = { state: "running", addresses: ["100.64.0.1", "fd7a:115c:a1e0::1", "mac.tail1.ts.net"] };
  m.panel.update(s);
  assert.match(txt(ts.querySelector('[data-role="ts-ips"]')), /100\.64\.0\.1, fd7a:115c:a1e0::1/);
  assert.equal(txt(ts.querySelector('[data-role="ts-name"]')), "MagicDNS names: mac.tail1.ts.net");
  s.me.tailscale = { state: "stopped", addresses: [] };
  m.panel.update(s);
  assert.equal(st(), "Tailscale is stopped or signed out");
  assert.equal(ts.querySelector('[data-role="ts-detail"]').hidden, true);
  for (const detail of ["Sign in to Tailscale to connect.", "Tailscale is waiting for computer approval.",
    "Tailscale is starting.", "Tailscale is stopped."]) {
    s.me.tailscale = { state: "stopped", addresses: [], detail };
    m.panel.update(s);
    assert.equal(st(), detail);
    assert.equal(ts.querySelector('[data-role="ts-detail"]').hidden, true);
    assert.equal(ts.querySelector('[data-role="ts-ips"]').hidden, true);
    assert.equal(ts.querySelector('[data-role="ts-name"]').hidden, true);
  }
  s.me.tailscale = { state: "unknown", addresses: [], detail: "Could not parse status" };
  m.panel.update(s);
  assert.equal(st(), "Tailscale status is unknown");
  assert.equal(txt(ts.querySelector('[data-role="ts-detail"]')), "Could not parse status");
  s.me.tailscale = { state: "absent", addresses: [] };
  m.panel.update(s);
  assert.equal(st(), "Tailscale was not found");
  assert.match(txt(ts.querySelector('[data-role="ts-advice"]')), /Install Tailscale/);
  s.me.tailscale = { state: "unknown", addresses: [] };
  m.panel.update(s);
  assert.equal(st(), "Tailscale status is unknown");
  assert.equal(ts.querySelector('[data-role="ts-advice"]').hidden, true);
  m.panel.update({ ...s, me: undefined });
  assert.equal(st(), "Tailscale status is unknown");
});

test("Tailscale: Periksa Tailscale, Coba (diagnose) dan Pasangkan (pair_with) sampai selesai", async () => {
  const m = await mountWith({ diagnose: () => ({}) }); // diagnose berhasil dimulai; hasil lewat event
  const ts = sec(m, "tailscale");
  const s = structuredClone(m.raw.state);
  s.candidates = [
    ...s.candidates,
    { name: "Mac Mini", addresses: ["100.64.0.9:24832", "100.64.0.10:24832"], source: "tailscale", paired_hint: true, ble_id: null },
    { name: "Server", addresses: ["server.tail1.ts.net"], source: "tailscale", paired_hint: false, ble_id: null },
  ];
  m.panel.update(s);
  ts.querySelector('[data-action="ts-probe"]').click();
  await tick();
  assert.deepEqual(cmds(m, "tailscale_probe").length, 1);
  assert.equal(sec(m, "lan").querySelector('[data-candidate="Mac Mini"]'), null);
  const row = ts.querySelector('[data-candidate="Mac Mini"]');
  row.querySelector('[data-action="try"]').click();
  await tick();
  expectCheck(m, "100.64.0.9:24832");
  // hasil diagnosis lewat event
  sendDiagnosis(m, { type: "diagnosis", endpoint: "100.64.0.9:24832", steps: [{ name: "tcp", status: "ok", detail: "connected", elapsed_ms: 4 }] });
  assert.equal(role(m, "verdict").getAttribute("data-state"), "unknown");
  assert.doesNotMatch(txt(role(m, "verdict")), /can pair/);
  assert.equal(m.root.querySelector('[data-step="tcp"]').getAttribute("data-status"), "ok");
  row.querySelector('[data-action="pair"]').click();
  await tick();
  assert.deepEqual(cmds(m, "pair_with"), [{ cmd: "pair_with", args: { endpoint: { type: "ip", value: "100.64.0.9:24832" } } }]);
  completePair(m);
  // nama MagicDNS tanpa port -> port bawaan me.port
  ts.querySelector('[data-candidate="Server"]').querySelector('[data-action="pair"]').click();
  await tick();
  assert.equal(cmds(m, "pair_with")[1].args.endpoint.value, "server.tail1.ts.net:24832");
});

// ---- update ----
test("update me-render tanpa menghapus isi input", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  const man = sec(m, "manual");
  const host = man.querySelector('[data-field="host"]');
  host.value = "ketikan.saya";
  m.panel.update(m.raw.state);
  m.panel.update(m.raw.state);
  assert.equal(sec(m, "manual").querySelector('[data-field="host"]'), host); // elemen sama
  assert.equal(host.value, "ketikan.saya");
});

test("an unknown system never claims support and does not throw", async () => {
  const m = await mountPanel("connect", { ctx: { os: undefined } });
  const s = structuredClone(m.raw.state);
  s.support = [{ os: "macos", role: "controller", feature: "capture", route: "lan", status: "passed" }];
  m.panel.update(s);
  assert.equal(txt(m.root.querySelector('[data-role="common-support"]')), "Not tested on this system yet");
});

// ---- W-4: celah mutan ----
test("manual: port kustom host:port sampai ke diagnose dan pair_with", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  const man = sec(m, "manual");
  man.querySelector('[data-field="host"]').value = "10.0.0.2:30000";
  man.querySelector('[data-action="check"]').click();
  await tick();
  expectCheck(m, "10.0.0.2:30000");
  man.querySelector('[data-action="pair"]').click();
  await tick();
  assert.deepEqual(cmds(m, "pair_with"), [{ cmd: "pair_with", args: { endpoint: { type: "ip", value: "10.0.0.2:30000" } } }]);
});

test("parseManual: batas host tepat 253 byte diterima, 254 ditolak (routes::valid_host)", () => {
  const l63 = "a".repeat(63);
  const h253 = `${l63}.${l63}.${l63}.${"b".repeat(61)}`; // 63*3 + 61 + 3 titik = 253
  const h254 = `${l63}.${l63}.${l63}.${"b".repeat(62)}`;
  assert.equal(h253.length, 253);
  assert.equal(h254.length, 254);
  assert.equal(parseManual(h253, 80).canonical, `${h253}:80`);
  assert.equal(parseManual(`${h253}.`, 80).canonical, `${h253}:80`); // titik akhir dibuang dulu
  assert.equal(parseManual(h254, 80).code, "BadHost");
  assert.equal(parseManual(`${h254}.`, 80).code, "BadHost");
});

test("parseManual: pangkas = char::is_whitespace Rust (U+0085 dipangkas, U+FEFF tidak)", () => {
  assert.equal(parseManual("\u0085host\u0085", 80).canonical, "host:80"); // JS trim() tidak memangkas U+0085
  assert.equal(parseManual("﻿host", 80).code, "BadHost"); // JS trim() memangkas U+FEFF, Rust tidak
  assert.equal(parseManual("host﻿", 80).code, "BadHost");
  assert.equal(parseManual("﻿10.0.0.2", 80).code, "BadHost");
  assert.equal(parseManual("﻿", 80).code, "BadHost"); // bukan kosong: U+FEFF tidak dipangkas
});

test("parseManual: seri run nol IPv6 memadatkan run PERTAMA (Display Rust)", () => {
  assert.equal(parseManual("1:0:0:2:0:0:3:4", 24832).canonical, "[1::2:0:0:3:4]:24832");
  assert.equal(parseManual("[1:0:0:2:0:0:3:4]:9", 1).canonical, "[1::2:0:0:3:4]:9");
});

// ---- W-5: diagnose gagal tidak meninggalkan "Memeriksa ..." ----
test("diagnose gagal: blok diagnosis tersembunyi, galat tampil, event susulan diabaikan", async () => {
  const m = await mountWith({ diagnose: () => { throw { code: "belum_tersedia", message: "x" }; } });
  const man = sec(m, "manual");
  const diag = m.root.querySelector('[data-role="diagnosis"]');
  man.querySelector('[data-field="host"]').value = "10.0.0.2";
  man.querySelector('[data-action="check"]').click();
  await tick();
  assert.equal(diag.hidden, true);
  assert.ok(!txt(diag).includes("Checking"));
  assert.match(txt(m.root.querySelector('[data-role="error"]')), /unavailable/);
  sendDiagnosis(m, { type: "diagnosis", endpoint: "10.0.0.2:24832", steps: [{ name: "tcp", status: "ok", detail: "", elapsed_ms: 1 }] });
  assert.equal(diag.hidden, true);
  assert.equal(m.root.querySelector('[data-step="tcp"]'), null);
});

// ---- batas alamat manual dari engine ----
test("pair_with menolak alamat_manual_penuh -> LIMIT_MESSAGE yang jelas", async () => {
  const m = await mountWith({ pair_with: () => { throw { code: "alamat_manual_penuh", message: "mentah" }; } });
  const man = sec(m, "manual");
  man.querySelector('[data-field="host"]').value = "10.0.0.2";
  man.querySelector('[data-action="pair"]').click();
  await tick();
  const e = m.root.querySelector('[data-role="error"]');
  assert.equal(txt(e), LIMIT_MESSAGE);
  assert.equal(e.hidden, false);
  assert.match(LIMIT_MESSAGE, /8 manual addresses.*Remove one/i);
});

// ---- WS-74: BLE fungsional + visibilitas panel ----
/** Pasang connect dengan handler tambahan; opsi hidden = root disembunyikan sebelum mount (seperti index.html). */
async function mountVis(handlers = {}, { hidden = false, ble = true } = {}) {
  const env = await setupFake();
  env.ipc.useFake({ ...env.fake, handlers: { ...env.fake.handlers, lan_browse: () => ({}), ble_browse: () => ({}), ...handlers } });
  const doc = createDocument(["connect"]);
  const root = doc.querySelector('[data-panel="connect"]');
  if (hidden) root.setAttribute("hidden", "");
  const s = structuredClone(env.raw.state);
  s.settings.experimental.ble = ble;
  env.state.reset();
  const panel = connect.mount(root, { ipc: env.ipc, state: { get: () => s }, on_file_drop() { return () => {}; }, notify() {}, os: "macos" });
  return { ...env, root, panel, s };
}
const bleSec = (m) => sec(m, "ble");
const bleOnOff = (m) => cmds(m, "ble_browse").map((c) => c.args.on);

test("Bluetooth handles an unplugged adapter, independent roles, retries and stale scan errors", async () => {
  const m = await mountVis({ retry_listening: () => ({}) });
  const { s } = m;
  const scan = bleSec(m).querySelector('[data-action="ble-scan"]');
  const retry = bleSec(m).querySelector('[data-action="ble-retry"]');
  const incoming = bleSec(m).querySelector('[data-role="ble-incoming"]');
  const error = bleSec(m).querySelector('[data-role="ble-error"]');
  s.support = [{ os: "windows", route: "ble", status: "pending-validation" }];
  s.me.listening = s.settings.listening = true;
  s.backends = { session: "windows", ble: false, radio: null };
  m.panel.update(s);
  assert.match(txt(incoming), /Find computers.*retry/);
  assert.ok(!scan.disabled);
  s.backends.ble = true;
  const radio = s.backends.radio = { scan_id: 4, scan: "unavailable", advertising: "unsupported" };
  m.panel.update(s);
  assert.match(txt(incoming), /Turn on Bluetooth/);
  radio.scan = "unsupported";
  m.panel.update(s);
  assert.match(txt(incoming), /local network/);
  assert.doesNotMatch(txt(incoming), /searching from this computer/);
  radio.scan = "idle";
  m.panel.update(s);
  assert.match(txt(incoming), /searching from this computer/);
  radio.scan = "unavailable";
  assert.ok(!scan.disabled && !retry.hidden);
  retry.click();
  await tick();
  assert.deepEqual(cmds(m, "retry_listening").map(c => c.args), [{ target: "bluetooth" }]);
  scan.click();
  await tick();
  m.panel.update(s);
  assert.equal(scan.getAttribute("aria-pressed"), "true");
  radio.scan_id++;
  radio.scan = "permission_denied";
  m.panel.update(s);
  assert.equal(scan.getAttribute("aria-pressed"), "false");
  assert.match(txt(error), /Allow Bluetooth access/);
  scan.click();
  await tick();
  radio.scan_id++;
  radio.scan = radio.advertising = "active";
  m.panel.update(s);
  assert.equal(error.hidden, true);
  assert.equal(retry.hidden, true);
  assert.equal(scan.getAttribute("aria-pressed"), "true");
  m.panel.unmount();
  assert.deepEqual(bleOnOff(m), [true, true, false]);
});

test("a slow Bluetooth start cannot outlive the panel and a delayed stop cannot cancel a retry", async () => {
  const releases = [];
  const m = await mountVis({ ble_browse: () => new Promise(resolve => releases.push(resolve)) });
  const scan = bleSec(m).querySelector('[data-action="ble-scan"]');
  const error = bleSec(m).querySelector('[data-role="ble-error"]');
  const radio = { scan_id: 3, scan: "idle", advertising: "idle" };
  m.s.support = [{ os: "macos", route: "ble", status: "pending-validation" }];
  m.s.backends = { session: "macos", ble: true, radio };
  m.panel.update(m.s);
  scan.click();
  scan.click();
  scan.click();
  assert.deepEqual(bleOnOff(m), [true]);
  releases.shift()();
  await tick();
  assert.deepEqual(bleOnOff(m), [true, false]);
  releases.shift()();
  await tick();
  assert.deepEqual(bleOnOff(m), [true, false, true]);
  // Even the snapshot of the first accepted scan arrived after retry.
  radio.scan_id = 4;
  radio.scan = "permission_denied";
  m.panel.update(m.s);
  assert.equal(scan.getAttribute("aria-pressed"), "true");
  assert.equal(error.hidden, true);
  m.panel.unmount();
  assert.deepEqual(bleOnOff(m), [true, false, true]);
  releases.shift()();
  await tick();
  assert.deepEqual(bleOnOff(m), [true, false, true, false]);
  releases.shift()();
});

test("BLE: daftar kandidat hanya menawarkan ID yang diterima parser rute", async () => {
  const m = await mountVis();
  const cases = netFixture("ble_ids");
  const s = structuredClone(m.s);
  s.candidates = cases.map(([ble_id], i) => ({
    name: `Phone${i}`, addresses: [], source: "ble", paired_hint: false, ble_id,
  }));
  m.panel.update(s);
  for (const [i, [id, valid]] of cases.entries()) {
    const candidate = bleSec(m).querySelector(`[data-candidate="Phone${i}"]`);
    assert.equal(!!candidate, valid, JSON.stringify(id));
  }
});

test("Bluetooth pairing guidance is available only after opting in", async () => {
  const off = await mountVis({}, { ble: false });
  assert.equal(bleSec(off).hidden, true);
  const on = await mountVis();
  assert.equal(bleSec(on).hidden, false);
  assert.match(txt(bleSec(on).querySelector('[data-role="ble-help"]')), /Open Connect a computer on each/);
  assert.equal(bleSec(on).querySelector('[data-role="ble-status"]').getAttribute("aria-live"), "polite");
});

test("BLE: pindai memanggil ble_browse on lalu off; tombol dan status mengikuti", async () => {
  const m = await mountVis();
  const btn = bleSec(m).querySelector('[data-action="ble-scan"]');
  assert.equal(txt(btn), "Find computers");
  btn.click();
  await tick();
  assert.deepEqual(bleOnOff(m), [true]);
  assert.equal(txt(btn), "Stop searching");
  assert.match(txt(bleSec(m).querySelector('[data-role="ble-status"]')), /Searching/);
  btn.click();
  await tick();
  assert.deepEqual(bleOnOff(m), [true, false]);
  assert.equal(txt(btn), "Find computers");
  assert.equal(bleSec(m).querySelector('[data-role="ble-status"]').hidden, true);
});

test("BLE: kandidat ble dirender (nama, rssi bila ada) dan Pasangkan mengirim endpoint ble persis", async () => {
  const m = await mountVis();
  const s = structuredClone(m.s);
  s.candidates = [
    { name: "Phone", addresses: [], source: "ble", paired_hint: false, ble_id: "AA:BB:CC:DD:EE:FF", rssi: -62 },
    { name: "Jam", addresses: [], source: "ble", paired_hint: false, ble_id: "id-2" },
    { name: "Linux Laptop", addresses: ["192.168.1.31:24832"], source: "lan", paired_hint: false, ble_id: null },
  ];
  m.panel.update(s);
  const rows = bleSec(m).querySelectorAll("li");
  assert.equal(rows.length, 2);
  assert.match(txt(rows[0].querySelector('[data-role="rssi"]')), /-62 dBm/);
  assert.equal(rows[1].querySelector('[data-role="rssi"]'), null);
  assert.equal(sec(m, "lan").querySelector('[data-candidate="Phone"]'), null);
  rows[0].querySelector('[data-action="pair"]').click();
  await tick();
  assert.deepEqual(cmds(m, "pair_with"), [{ cmd: "pair_with", args: { endpoint: { type: "ble", value: "AA:BB:CC:DD:EE:FF" } } }]);
});

const BLE_OFF_TEXT = "Check Bluetooth in Settings and allow access on this computer, then try Find computers again.";
test("BLE: galat belum_tersedia tampil di section dan pindai tidak dianggap menyala", async () => {
  const m = await mountVis({
    ble_browse: () => { throw { code: "belum_tersedia", message: "x" }; },
    pair_with: () => { throw { code: "belum_tersedia", message: "x" }; },
  });
  const btn = bleSec(m).querySelector('[data-action="ble-scan"]');
  btn.click();
  await tick();
  const err = bleSec(m).querySelector('[data-role="ble-error"]');
  assert.equal(txt(err), BLE_OFF_TEXT);
  assert.equal(err.hidden, false);
  assert.equal(txt(btn), "Find computers");
  // klik lagi = coba ulang on (bukan off)
  btn.click();
  await tick();
  assert.deepEqual(bleOnOff(m), [true, true]);
  // pasangkan gagal -> galat di section BLE
  const s = structuredClone(m.s);
  s.candidates = [{ name: "Phone", addresses: [], source: "ble", paired_hint: false, ble_id: "AA" }];
  m.panel.update(s);
  bleSec(m).querySelector('[data-action="pair"]').click();
  await tick();
  assert.equal(txt(err), BLE_OFF_TEXT);
});

test("BLE: pindai berhenti saat panel disembunyikan, saat experimental.ble dimatikan, dan saat unmount", async () => {
  // disembunyikan
  let m = await mountVis();
  bleSec(m).querySelector('[data-action="ble-scan"]').click();
  await tick();
  m.root.setAttribute("hidden", "");
  assert.deepEqual(bleOnOff(m), [true, false]);
  assert.equal(txt(bleSec(m).querySelector('[data-action="ble-scan"]')), "Find computers");
  // experimental.ble dimatikan
  m = await mountVis();
  bleSec(m).querySelector('[data-action="ble-scan"]').click();
  await tick();
  const off = structuredClone(m.s);
  off.settings.experimental.ble = false;
  m.panel.update(off);
  assert.deepEqual(bleOnOff(m), [true, false]);
  assert.equal(bleSec(m).hidden, true);
  // unmount
  m = await mountVis();
  bleSec(m).querySelector('[data-action="ble-scan"]').click();
  await tick();
  m.panel.unmount();
  assert.deepEqual(bleOnOff(m), [true, false]);
  // unmount tanpa pindai: tidak memanggil ble_browse
  m = await mountVis();
  m.panel.unmount();
  assert.deepEqual(bleOnOff(m), []);
});

test("LAN (K-33): browse sejak dipasang walau tersembunyi; tidak berhenti saat disembunyikan/ditampilkan; berhenti saat unmount", async () => {
  const m = await mountVis({}, { hidden: true });
  await tick();
  assert.deepEqual(cmds(m, "lan_browse"), [{ cmd: "lan_browse", args: { on: true } }]);
  m.root.removeAttribute("hidden");
  m.root.setAttribute("hidden", "");
  m.root.removeAttribute("hidden");
  assert.equal(cmds(m, "lan_browse").length, 1);
  m.panel.unmount();
  assert.deepEqual(cmds(m, "lan_browse").map((c) => c.args.on), [true, false]);
  // dipasang tersembunyi lalu unmount: tetap on lalu off
  const h = await mountVis({}, { hidden: true });
  h.panel.unmount();
  assert.deepEqual(cmds(h, "lan_browse").map((c) => c.args.on), [true, false]);
});

test("visibilitas: jalur MutationObserver (browser nyata) memicu sinkronisasi yang sama", async () => {
  const prev = globalThis.MutationObserver;
  let cb, disconnected = false;
  globalThis.MutationObserver = class { constructor(f) { cb = f; } observe() {} disconnect() { disconnected = true; } };
  try {
    const m = await mountVis();
    const bleSecEl = bleSec(m);
    bleSecEl.querySelector('[data-action="ble-scan"]').click();
    await tick();
    m.root.attrs.set("hidden", ""); // mutasi atribut tanpa melewati setAttribute
    cb();
    assert.deepEqual(bleOnOff(m), [true, false]);
    assert.equal(cmds(m, "lan_browse").length, 1); // LAN tidak terpengaruh visibilitas
    m.panel.unmount();
    assert.equal(disconnected, true);
  } finally {
    globalThis.MutationObserver = prev;
  }
});

// ---- audit UI/UX 2 ----
test("preferredAddress: IPv4 biasa, lalu IPv6 global, link-local paling akhir", () => {
  const pick = connect.preferredAddress;
  assert.equal(pick(["fe80::1", "169.254.1.2", "192.168.1.20"]), "192.168.1.20");
  assert.equal(pick(["[fe80::1]:24832", "[2001:db8::5]:24832"]), "[2001:db8::5]:24832");
  assert.equal(pick(["fe80::1", "169.254.1.2"]), "169.254.1.2");
  assert.equal(pick(["10.0.0.2:24832", "10.0.0.3"]), "10.0.0.2:24832", "urutan asal dipertahankan dalam kelas");
  assert.equal(pick(["laptop.local", "fe80::1"]), "laptop.local");
  assert.equal(pick([]), null);
  assert.equal(pick(undefined), null);
});

test("LAN: kandidat beralamat lebih dari satu bisa dipasangkan lewat alamat lain", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  const s = structuredClone(m.raw.state);
  s.candidates = [{ name: "Ganda", addresses: ["fe80::2", "10.0.0.7", "192.168.1.31"], source: "lan", paired_hint: false, ble_id: null }];
  m.panel.update(s);
  const row = () => sec(m, "lan").querySelector('[data-candidate="Ganda"]');
  const sel = row().querySelector('[data-field="candidate-address"]');
  assert.deepEqual(sel.children.map((o) => o.getAttribute("value")), ["10.0.0.7", "192.168.1.31", "fe80::2"]);
  row().querySelector('[data-action="pair"]').click();
  await tick();
  completePair(m);
  sel.value = "192.168.1.31";
  sel.dispatch("change");
  row().querySelector('[data-action="pair"]').click();
  await tick();
  assert.deepEqual(cmds(m, "pair_with").map((c) => c.args.endpoint.value), ["10.0.0.7:24832", "192.168.1.31:24832"]);
  // Satu alamat: tanpa pemilih.
  const one = structuredClone(m.raw.state);
  m.panel.update(one);
  assert.equal(sec(m, "lan").querySelector('[data-candidate="Linux Laptop"]').querySelector('[data-field="candidate-address"]'), null);
  m.panel.unmount();
});

test("LAN: dua kandidat bernama sama memakai alamat yang terlihat di barisnya", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  const s = structuredClone(m.raw.state);
  s.candidates = [
    { name: "laptop", addresses: ["10.0.0.1", "laptop-a.local"], source: "lan", paired_hint: false, ble_id: null },
    { name: "laptop", addresses: ["10.0.0.2", "laptop-b.local"], source: "lan", paired_hint: false, ble_id: null },
  ];
  m.panel.update(s);
  const rows = () => sec(m, "lan").querySelectorAll('[data-candidate="laptop"]');
  const sel = (i) => rows()[i].querySelector('[data-field="candidate-address"]');
  sel(0).value = "laptop-a.local"; sel(0).dispatch("change");
  sel(1).value = "laptop-b.local"; sel(1).dispatch("change");
  rows()[0].querySelector('[data-action="pair"]').click();
  await tick();
  assert.equal(cmds(m, "pair_with").at(-1).args.endpoint.value, "laptop-a.local:24832");
  m.panel.unmount();
});

test("LAN: alamat pilihan bertahan saat discovery menambah alamat", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  const s = structuredClone(m.raw.state);
  s.candidates = [{ name: "Ganda", addresses: ["10.0.0.7", "192.168.1.31"], source: "lan", paired_hint: false, ble_id: null }];
  m.panel.update(s);
  const row = () => sec(m, "lan").querySelector('[data-candidate="Ganda"]');
  const sel = () => row().querySelector('[data-field="candidate-address"]');
  sel().value = "192.168.1.31"; sel().dispatch("change");
  const s2 = structuredClone(s);
  s2.candidates[0].addresses = ["10.0.0.7", "192.168.1.31", "10.0.0.8"];
  m.panel.update(s2);
  assert.equal(sel().value, "192.168.1.31");
  row().querySelector('[data-action="pair"]').click();
  await tick();
  assert.equal(cmds(m, "pair_with").at(-1).args.endpoint.value, "192.168.1.31:24832");
  m.panel.unmount();
});

test("LAN: an IPv4 address is offered before link-local ones", async () => {
  const m = await mountVis({ pair_with: () => ({ attempt: 1 }) });
  m.panel.update({ ...m.s, candidates: [{ name: "Laptop", source: "lan", addresses: ["fe80::1", "169.254.2.3", "192.168.1.30"], paired_hint: false }] });
  sec(m, "lan").querySelector('[data-action="pair"]').click();
  await tick();
  assert.deepEqual(cmds(m, "pair_with")[0].args.endpoint, { type: "ip", value: "192.168.1.30:24832" });
  m.panel.unmount();
});

test("LAN: focus never moves to a different computer with the same name", async () => {
  Element.prototype.focus = function () { this.ownerDocument.activeElement = this; };
  try {
    const m = await mountVis();
    const lap = ip => ({ name: "laptop", source: "lan", addresses: [ip], paired_hint: false });
    const update = (...ips) => m.panel.update({ ...m.s, candidates: ips.map(lap) });
    const pairOf = ip => sec(m, "lan").querySelectorAll("[data-candidate]")
      .find(row => row.getAttribute("data-cand-addrs") === ip).querySelector('[data-action="pair"]');
    const doc = m.root.ownerDocument;
    update("100.64.0.1", "100.64.0.2", "100.64.0.3");
    doc.activeElement = pairOf("100.64.0.2");
    update("100.64.0.2", "100.64.0.3");
    assert.ok(doc.activeElement === pairOf("100.64.0.2"));
    update("100.64.0.3");
    assert.equal(doc.activeElement.textContent, "Computers on this network");
    update("100.64.0.3");
    assert.ok(sec(m, "lan").contains(doc.activeElement), "the heading keeps focus on the next snapshot");
    m.panel.unmount();
  } finally { delete Element.prototype.focus; }
});

test("LAN: fokus pemilih alamat bertahan saat perangkat lain ditemukan", async () => {
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); this.ownerDocument.activeElement = this; };
  try {
    const m = await mountPanel("connect", { ctx: { os: "macos" } });
    const s = structuredClone(m.raw.state);
    const laptop = { name: "Laptop", addresses: ["10.0.0.7", "192.168.1.31"], source: "lan", paired_hint: false, ble_id: null };
    s.candidates = [laptop];
    m.panel.update(s);
    const sel = () => sec(m, "lan").querySelector('[data-candidate="Laptop"]').querySelector('[data-field="candidate-address"]');
    m.root.ownerDocument.activeElement = sel();
    const s2 = structuredClone(s);
    s2.candidates = [{ name: "Kantor", addresses: ["10.0.0.9"], source: "lan", paired_hint: false, ble_id: null }, laptop];
    m.panel.update(s2);
    assert.ok(focused.at(-1) === sel(), "fokus kembali ke pemilih alamat Laptop");
    m.panel.unmount();
  } finally {
    delete Element.prototype.focus;
  }
});

test("LAN: tombol baris kandidat yang sudah dilepas tidak bereaksi sesudah unmount", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  m.panel.update(m.raw.state);
  const pair = sec(m, "lan").querySelector('[data-candidate="Linux Laptop"]').querySelector('[data-action="pair"]');
  m.panel.unmount();
  pair.click();
  await tick();
  assert.equal(cmds(m, "pair_with").length, 0);
});

// ---- menemukan dan memulai koneksi ----
const role = (m, r) => m.root.querySelector(`[data-role="${r}"]`);
const diagStart = async (m, host = "192.168.1.20") => {
  sec(m, "manual").querySelector('[data-field="host"]').value = host;
  sec(m, "manual").querySelector('[data-action="check"]').click();
  await tick();
};

test("the page reads as one task: steps, this computer, nearby computers, then other routes", async () => {
  const m = await mountVis();
  assert.equal(role(m, "steps").children.length, 3);
  const names = col => col.children.map(c => c.getAttribute("data-section") ?? c.getAttribute("data-role") ?? c.getAttribute("class"));
  assert.deepEqual(names(m.root), ["connect-head", "steps", "me", "connect-messages", null, "connect-grid"]);
  const [left, right] = m.root.children.at(-1).children;
  assert.deepEqual(names(left), ["lan", "diagnosis", "paired"]);
  assert.deepEqual(names(right), ["other"]);
  assert.deepEqual(names(right.children[0]).filter(n => n !== "group-title" && n),
    ["manual", "tailscale", "ble", "local-details", "firewall-help"]);
  assert.equal(sec(m, "me").querySelector('[data-role="support"]'), null);
  m.panel.update(m.s);
  for (const route of ["manual", "tailscale", "ble"]) assert.ok(!sec(m, route).querySelector("details").hasAttribute("open"), route);
});

test("manual address and diagnosis disclosures expose their native open state", async t => {
  const m = await mountWith({ diagnose: () => ({}) });
  t.after(() => m.panel.unmount());
  await diagStart(m);
  sendDiagnosis(m, m.raw.events.event_diagnosis);
  for (const root of [sec(m, "manual"), role(m, "diagnosis")]) {
    const box = root.querySelector("details");
    const toggle = box.querySelector("summary");
    assert.equal(toggle.getAttribute("role"), "button");
    for (const open of [true, false, true]) {
      if (open) box.setAttribute("open", "");
      else box.removeAttribute("open");
      box.dispatch("toggle");
      assert.equal(toggle.getAttribute("aria-expanded"), String(open));
    }
  }
});

test("the address form has a single entrance and says what each folded route has to offer", async () => {
  const m = await mountVis();
  assert.ok(!m.root.querySelector('[data-action="show-manual"]'));
  const box = sec(m, "manual").querySelector("details");
  assert.equal(box.hasAttribute("open"), false);
  assert.ok(m.panel.showManual() === sec(m, "manual").querySelector('[data-field="host"]'));
  assert.equal(box.hasAttribute("open"), true);
  const note = name => txt(sec(m, name).querySelector('[data-role="route-note"]'));
  const s = structuredClone(m.s);
  s.me.tailscale = { state: "running", addresses: [] };
  s.candidates = [{ name: "Lab", addresses: ["100.64.0.9"], source: "tailscale" }];
  m.panel.update(s);
  assert.equal(note("tailscale"), "1 found");
  s.candidates = [];
  m.panel.update(structuredClone(s));
  assert.equal(note("tailscale"), "Running");
  assert.equal(note("ble"), "");
  sec(m, "ble").querySelector('[data-action="ble-scan"]').click();
  await tick();
  assert.equal(note("ble"), "Searching…");
  m.panel.unmount();
});

test("manual: alamat komputer ini sendiri ditolak tanpa invoke", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  m.panel.update(m.raw.state); // me.addresses: 192.168.1.10, port 24832
  const man = sec(m, "manual");
  for (const [own, action] of [["192.168.1.10", "pair"], ["192.168.1.10:24832", "check"], ["100.101.102.103", "pair"]]) {
    man.querySelector('[data-field="host"]').value = own;
    man.querySelector(`[data-action="${action}"]`).click();
    await tick();
    assert.equal(txt(role(m, "error")), "That is this computer’s own address. Enter the other computer’s address.");
  }
  assert.equal(cmds(m, "pair_with").length + cmds(m, "diagnose").length, 0);
  man.querySelector('[data-field="host"]').value = "192.168.1.10:9"; // port lain: bukan alamat ini
  man.querySelector('[data-action="pair"]').click();
  await tick();
  assert.equal(cmds(m, "pair_with").length, 1);
});

test("a missing connection result offers a retry and repeated clicks start only one check", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const m = await mountWith({ diagnose: () => ({}) });
  t.after(() => m.panel.unmount());
  const manual = sec(m, "manual");
  manual.querySelector('[data-field="host"]').value = "office.local";
  const check = manual.querySelector('[data-action="check"]');
  check.click();
  check.click();
  await new Promise(setImmediate);
  assert.equal(cmds(m, "diagnose").length, 1);
  t.mock.timers.tick(30000);
  assert.equal(role(m, "diag-pending"), null);
  assert.match(txt(role(m, "verdict")), /not confirmed/);
  role(m, "diagnosis").querySelector('[data-action="recheck"]').click();
  assert.equal(cmds(m, "diagnose").length, 2);
  for (const steps of [[], [{ name: "resolve", status: "ok" }], [{ name: "tcp", status: "skipped" }]]) {
    sendDiagnosis(m, { endpoint: "office.local:24832", steps });
    assert.doesNotMatch(txt(role(m, "verdict")), /reachable|can pair/);
    role(m, "diagnosis").querySelector('[data-action="recheck"]').click();
  }
  sendDiagnosis(m, { endpoint: "office.local:24832", steps: [{ name: "tls", status: "ok" }] });
  t.mock.timers.tick(30000);
  assert.match(txt(role(m, "verdict")), /reachable/);
});

test("successful TLS never substitutes for checking the local pairing", async t => {
  const m = await mountWith({ diagnose: () => ({}) });
  t.after(() => m.panel.unmount());
  await diagStart(m);
  const endpoint = "192.168.1.20:24832";
  const result = (status, extra) => {
    const steps = pairedSteps();
    Object.assign(steps[3], { status, ...extra });
    sendDiagnosis(m, { type: "diagnosis", endpoint, steps });
  };
  result("failed", { code: "untrusted_peer", advice: "Check the address and compare the codes." });
  assert.equal(txt(role(m, "verdict")), `A computer at ${endpoint} responded. Its identity is unconfirmed.`);
  assert.match(txt(role(m, "verdict-advice")), /compare the codes/);
  role(m, "diagnosis").querySelector('[data-action="recheck"]').click();
  await tick();
  result("ok", {});
  assert.equal(txt(role(m, "verdict")), `A paired computer responded at ${endpoint}.`);
  assert.equal(role(m, "verdict-advice"), null);
});

test("a diagnosis event wins over a delayed command error", async t => {
  let reject;
  const m = await mountWith({ diagnose: () => new Promise((_, fail) => { reject = fail; }) });
  t.after(() => m.panel.unmount());
  await diagStart(m);
  sendDiagnosis(m, m.raw.events.event_diagnosis);
  reject({ message: "Late error" });
  await tick();
  assert.equal(role(m, "verdict")?.getAttribute("data-state"), "failed");
  assert.equal(role(m, "error").hidden, true);
});

test("diagnosis: vonis gagal dengan saran, vonis berhasil, baris dilewati tanpa detail ganda, periksa lagi", async () => {
  const m = await mountWith({ diagnose: () => ({}) });
  await diagStart(m);
  const ep = "192.168.1.20:24832";
  const { advice } = m.raw.events.diagnosis_failed;
  sendDiagnosis(m, { type: "diagnosis", endpoint: ep, steps: [
    { name: "resolve", status: "ok", detail: "1 address", elapsed_ms: 1 },
    m.raw.events.diagnosis_failed,
    { name: "tls", status: "skipped", detail: "Skipped because the TCP connection failed", elapsed_ms: 0 },
  ] });
  const diag = role(m, "diagnosis");
  assert.ok(diag.children[0] === role(m, "verdict"));
  assert.equal(txt(role(m, "verdict")), `Could not reach ${ep}.`);
  assert.equal(role(m, "verdict").getAttribute("data-state"), "failed");
  assert.equal(txt(diag.children[1]), advice);
  const tech = diag.querySelector("details");
  assert.equal(txt(tech.querySelector("summary")), "Technical details");
  assert.equal(tech.querySelectorAll("[data-step]").length, 3);
  const skipped = tech.querySelector('[data-step="tls"]');
  assert.equal(txt(skipped.querySelector('[data-role="result"]')).trim(), "Skipped");
  assert.equal(skipped.querySelector('[data-role="detail"]'), null);
  diag.querySelector('[data-action="recheck"]').click();
  await tick();
  assert.deepEqual(cmds(m, "diagnose").map((c) => c.args.endpoint), [ep, ep]);
  sendDiagnosis(m, { type: "diagnosis", endpoint: ep, steps: [
    { name: "tcp", status: "ok", detail: "connected", elapsed_ms: 1 },
    { name: "tls", status: "ok", detail: "", elapsed_ms: 1 },
  ] });
  assert.equal(txt(role(m, "verdict")), `${ep} is reachable. The computer’s identity was not checked.`);
  assert.notEqual(role(m, "verdict").getAttribute("data-state"), "failed");
  assert.equal(role(m, "verdict-advice"), null);
});

test("terpasang tetapi luring: Connect memanggil peer_connect; Check connection mendiagnosis alamat tanpa last:", async () => {
  const m = await mountWith({ diagnose: () => ({}), peer_connect: () => ({}), peer_disconnect: () => ({}) });
  const s = structuredClone(m.raw.state); // Office PC daring, Mac Mini luring
  const mini = s.peers.find((p) => !p.online);
  mini.addresses = ["ble://abc", "last:100.64.0.9:24832"];
  m.panel.update(s);
  const section = sec(m, "paired");
  assert.equal(section.hidden, false);
  assert.deepEqual(section.querySelectorAll("li").map((r) => r.getAttribute("data-peer")), [mini.id]);
  const row = section.querySelector("li");
  assert.equal(txt(row.querySelector('[data-role="peer-status"]')), "Disconnected");
  assert.equal(txt(row.querySelector("details").querySelector("p")), "connection refused");
  assert.equal(txt(row.querySelector('[data-action="connect"]')), "Reconnect");
  row.querySelector('[data-action="connect"]').click();
  row.querySelector('[data-action="connect"]').click();
  await tick();
  assert.deepEqual(cmds(m, "peer_connect"), [{ cmd: "peer_connect", args: { peer: mini.id } }]);
  row.querySelector('[data-action="try"]').click();
  await tick();
  expectCheck(m, "100.64.0.9:24832");
  // baris yang tidak berubah tidak dibangun ulang
  m.panel.update(structuredClone(s));
  assert.ok(sec(m, "paired").querySelector("li") === row);
  const s2 = structuredClone(s);
  Object.assign(s2.peers.find((p) => !p.online), { connecting: true, addresses: [] });
  m.panel.update(s2);
  const row2 = sec(m, "paired").querySelector("li");
  assert.equal(txt(row2.querySelector('[data-role="peer-status"]')), "Connecting…");
  assert.equal(row2.querySelector("details"), null);
  assert.equal(row2.querySelector('[data-action="connect"]'), null);
  row2.querySelector('[data-action="disconnect"]').click();
  await tick();
  assert.deepEqual(cmds(m, "peer_disconnect").map(c => c.args.peer), [mini.id]);
  assert.equal(row2.querySelector('[data-action="try"]'), null);
  Object.assign(s2.peers.find((p) => !p.online), { connecting: false, last_error: null });
  m.panel.update(structuredClone(s2));
  assert.equal(txt(sec(m, "paired").querySelector('[data-role="peer-status"]')), "Disconnected");
  // semua daring: section disembunyikan
  for (const p of s2.peers) p.online = true;
  m.panel.update(structuredClone(s2));
  assert.equal(sec(m, "paired").hidden, true);
});

test("the pairing window waits for the engine before offering the opposite action", async t => {
  let failClose;
  const m = await mountWith({ pairing_open() {}, pairing_close: () => new Promise((_, fail) => { failClose = fail; }) }, { os: "windows" });
  t.after(() => m.panel.unmount());
  const update = open_until => m.panel.update({ ...m.raw.state, pairing: { open_until, attempts_left: 2 } });
  const open = m.root.querySelector('[data-action="pairing-open"]'), close = m.root.querySelector('[data-action="pairing-close"]');
  update(null);
  open.click();
  open.click();
  await tick();
  update(null);
  assert.equal(open.getAttribute("aria-disabled"), "true");
  assert.equal(cmds(m, "pairing_open").length, 1);
  update(Date.now() + 60000);
  assert.ok(open.hidden && !close.hidden && !close.hasAttribute("aria-disabled"));
  close.click();
  close.click();
  assert.equal(cmds(m, "pairing_close").length, 1);
  update(null);
  failClose(new Error("Old close failure"));
  await tick();
  assert.ok(!open.hidden && !open.hasAttribute("aria-disabled"));
  assert.ok(role(m, "error").hidden);
});

test("asking to connect accepts requests once, and nothing else reopens the window", async t => {
  const m = await mountWith({ pairing_open() {}, pairing_close() {}, pair_with: () => ({ attempt: 5 }) }, { os: "windows" });
  t.after(() => m.panel.unmount());
  t.mock.timers.enable({ apis: ["Date", "setTimeout"], now: 1795949950000 });
  const settle = () => new Promise(setImmediate);
  const update = (pairing, me = {}) => m.panel.update({ ...m.raw.state, pairing, me: { ...m.raw.state.me, ...me } });
  const opened = () => cmds(m, "pairing_open").length;
  update({}, { listening: false });
  m.panel.begin();
  await settle();
  assert.equal(opened(), 0, "incoming connections stay off");
  update({ awaiting_decision: true, incoming_attempt: 3 });
  m.panel.begin();
  await settle();
  assert.equal(opened(), 0, "a code is already waiting for an answer");
  update({});
  m.panel.begin();
  m.panel.begin();
  await settle();
  assert.equal(opened(), 1);
  update({ open_until: Date.now() + 60000, attempts_left: 3 });
  m.panel.begin();
  assert.equal(opened(), 1);
  assert.equal(txt(role(m, "countdown")), "1:00 left · 3 attempts left");
  const stop = m.root.querySelector('[data-action="pairing-close"]');
  t.mock.timers.tick(15000);
  assert.equal(txt(role(m, "countdown")), "0:45 left · 3 attempts left");
  update({ open_until: Date.now() + 45000, attempts_left: 1 });
  assert.equal(txt(role(m, "countdown")), "0:45 left · 1 attempt left");
  assert.ok(m.root.querySelector('[data-action="pairing-close"]') === stop, "the button keeps its place and focus");
  t.mock.timers.tick(46000);
  assert.ok(role(m, "countdown").hidden && stop.hidden);
  assert.match(txt(role(m, "pairing-open")), /60 seconds are over/);
  t.mock.timers.tick(600000);
  assert.equal(opened(), 1, "expiry never reopens the window");
});

test("connecting from this side stops accepting requests once it succeeds", async t => {
  let attempt = 0;
  const m = await mountWith({ pairing_close() {}, pair_with: () => ({ attempt: ++attempt }) }, { os: "windows" });
  t.after(() => m.panel.unmount());
  const result = extra => m.ipc.emit(m.ipc.EVENTS.pairing, { type: "pairing_result", attempt, ...extra });
  const dial = async () => { sec(m, "lan").querySelector('[data-action="pair"]').click(); await tick(); };
  m.panel.update({ ...m.raw.state, pairing: { open_until: Date.now() + 50000, attempts_left: 3 } });
  await dial();
  result({ ok: false, why: "rejected" });
  assert.equal(cmds(m, "pairing_close").length, 0, "a declined request can still be answered from the other side");
  await dial();
  result({ ok: true });
  assert.equal(cmds(m, "pairing_close").length, 1);
  m.panel.update({ ...m.raw.state, pairing: {} });
  await dial();
  result({ ok: true });
  assert.equal(cmds(m, "pairing_close").length, 1);
});

// Devices reports the outcome of a request that was started on this page.
async function retryAcrossPanels(t) {
  const env = await setupFake();
  let attempt = 0;
  const address = "192.168.1.20:24832";
  const other = "192.168.1.25:24832";
  const result = (ok, why, id = attempt) => env.ipc.emit(env.ipc.EVENTS.pairing,
    { type: "pairing_result", attempt: id, ok, why });
  let early;
  env.ipc.useFake({ ...env.fake, handlers: { ...env.fake.handlers, diagnose() {},
    pairing_open() { throw new Error("Pairing is temporarily unavailable."); }, pair_with() {
    attempt++;
    early?.();
    return { attempt };
  } } });
  const doc = createDocument(["devices", "connect"]);
  const notices = new Map();
  let seq = 0;
  const ctx = { ipc: env.ipc, state: env.state, os: "windows",
    notify(text) { notices.set(++seq, text); return seq; },
    dismiss_notice(id) { notices.delete(id); },
  };
  const devices = doc.querySelector('[data-panel="devices"]');
  const panel = (await import("../ui/panels/devices.js")).mount(devices, ctx);
  const root = doc.querySelector('[data-panel="connect"]');
  const network = connect.mount(root, ctx);
  t.after(() => { panel.unmount(); network.unmount(); });
  const s = { ...env.raw.state, pairing: {}, peers: [], candidates: [
    { source: "lan", name: "Desk", addresses: [address] },
    { source: "lan", name: "Laptop", addresses: [other] },
  ] };
  panel.update(s);
  network.update(s);
  const at = name => role({ root }, name);
  const manual = sec({ root }, "manual");
  const host = manual.querySelector('[data-field="host"]');
  host.value = "192.168.1.20";
  const timeout = async () => {
    manual.querySelector('[data-action="pair"]').click();
    await tick();
    result(false, "connection_timeout");
    assert.match(at("error").textContent, /timed out/);
    assert.ok(at("diag-pending"));
  };
  const late = () => sendDiagnosis(env,
    { endpoint: address, steps: [{ name: "tcp", status: "failed", code: "timeout" }] });
  const retry = async (index = 0, beforeReply) => {
    early = beforeReply;
    sec({ root }, "lan").querySelector(`[data-candidate="${["Desk", "Laptop"][index]}"]`).querySelector('[data-action="pair"]').click();
    await tick();
    early = null;
    assert.deepEqual(cmds(env, "pair_with").at(-1).args.endpoint, { type: "ip", value: index ? other : address });
  };
  return { env, at, host, timeout, late, retry, result, devices, panel, network, manual, notices };
}

async function mountWithPendingCheckListener(t) {
  const env = await setupFake();
  env.ipc.useFake({ ...env.fake, handlers: { ...env.fake.handlers, diagnose() {} } });
  let ready, fail;
  const waiting = new Promise((resolve, reject) => { ready = resolve; fail = reject; });
  let first = true;
  const ipc = { ...env.ipc, listen(event, callback, required) {
    const stop = env.ipc.listen(event, callback, required);
    if (event === env.ipc.EVENTS.diagnosis) {
      assert.equal(required, true);
      if (first) stop.ready = waiting;
      first = false;
    }
    return stop;
  } };
  const root = createDocument(["connect"]).querySelector('[data-panel="connect"]');
  const panel = connect.mount(root, { ipc, state: env.state, os: "windows" });
  t.after(() => panel.unmount());
  return { ...env, panel, root, ready, fail };
}

test("the checks listener is ready before dispatch and superseded checks never leave the panel", async t => {
  const m = await mountWithPendingCheckListener(t);
  await diagStart(m);
  assert.ok(role(m, "diag-pending"));
  await diagStart(m, "other.local");
  assert.equal(cmds(m, "diagnose").length, 0);
  m.ready();
  await tick();
  expectCheck(m, "other.local:24832");
});

test("a failed checks subscription clears the spinner and explains how to retry", async t => {
  const m = await mountWithPendingCheckListener(t);
  await diagStart(m);
  m.fail(new Error("private ipc details"));
  await tick();
  assert.equal(cmds(m, "diagnose").length, 0);
  assert.equal(role(m, "diag-pending"), null);
  assert.equal(txt(role(m, "error")), "Connection checks are unavailable. Select Check connection to try again.");
});

test("a stalled diagnostic listener is retired before a retry, even if it resolves later", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const m = await mountWithPendingCheckListener(t);
  const check = async host => {
    const manual = sec(m, "manual");
    manual.querySelector('[data-field="host"]').value = host;
    manual.querySelector('[data-action="check"]').click();
    await new Promise(setImmediate);
  };
  await check("192.168.1.20");
  t.mock.timers.tick(6000);
  await new Promise(setImmediate);
  assert.equal(role(m, "diag-pending"), null);
  assert.equal(cmds(m, "diagnose").length, 0);
  await check("other.local");
  m.ready();
  await new Promise(setImmediate);
  expectCheck(m, "other.local:24832");
  sendDiagnosis(m, { endpoint: "other.local:24832", steps: [{ name: "tcp", status: "ok" }] });
  assert.match(txt(role(m, "verdict")), /is reachable/);
});

test("a new connection check recovers after a registration failure without replaying the command", async t => {
  const m = await mountWithPendingCheckListener(t);
  await diagStart(m);
  m.fail(new Error("private ipc details"));
  await tick();
  assert.equal(cmds(m, "diagnose").length, 0);
  await diagStart(m, "other.local");
  expectCheck(m, "other.local:24832");
  sendDiagnosis(m, { endpoint: "other.local:24832", steps: [{ name: "tcp", status: "ok" }] });
  assert.match(txt(role(m, "verdict")), /is reachable/);
});

test("a paired verdict requires complete and consistent native diagnostic steps", async t => {
  const m = await mountWith({ diagnose() {} });
  t.after(() => m.panel.unmount());
  const endpoint = "192.168.1.20:24832";
  for (const breakReply of [
    steps => { steps[1].elapsed_ms = "2"; },
    steps => { steps[1].elapsed_ms = -1; },
    steps => { steps[1].elapsed_ms = 1.5; },
    steps => { steps[1].elapsed_ms = null; },
    steps => { delete steps[2].elapsed_ms; },
    steps => { delete steps[1].detail; },
    steps => { steps[1].detail = null; },
    steps => { steps[3].code = "untrusted_peer"; },
    steps => { steps[2].advice = "Try again."; },
    steps => { steps.splice(1, 1); },
    steps => { steps[1].status = "skipped"; },
    steps => { steps[0].status = "skipped"; },
    steps => { steps.push({ ...steps[3], status: "skipped" }); },
    steps => { steps.push({ ...steps[1] }); },
    steps => { steps.reverse(); },
  ]) {
    await diagStart(m);
    const steps = pairedSteps();
    breakReply(steps);
    sendDiagnosis(m, { endpoint, steps });
    assert.equal(role(m, "diag-pending"), null);
    assert.doesNotMatch(txt(role(m, "verdict")), /paired computer/i);
    assert.equal(role(m, "verdict").getAttribute("data-state"), "unknown");
    assert.ok(role(m, "diagnosis").querySelector('[data-action="recheck"]'));
  }
  await diagStart(m);
  sendDiagnosis(m, { endpoint, steps: pairedSteps() });
  assert.equal(txt(role(m, "verdict")), `A paired computer responded at ${endpoint}.`);
  assert.equal(cmds(m, "pair_with").length, 0);
  assert.equal(cmds(m, "pairing_confirm").length, 0);
});

test("a previous pairing timeout in Devices identifies its address after a newer check", async t => {
  const { env, devices, timeout, at, host, manual } = await retryAcrossPanels(t);
  devices.hidden = true;
  await timeout();
  const error = devices.querySelector("[data-device-status]");
  for (const address of ["192.168.1.20:24832", "192.168.1.20:24850", "192.168.1.25:24832"]) {
    host.value = address;
    host.dispatch("input");
    manual.querySelector('[data-action="check"]').click();
    await tick();
    sendDiagnosis(env, { endpoint: address, steps: pairedSteps() });
    assert.match(at("verdict").textContent, /paired computer/i);
    assert.match(error.textContent, /192\.168\.1\.20:24832 timed out/);
  }
});

test("a malformed diagnostic step never leaves the check pending or confirms a paired device", async t => {
  const m = await mountWith({ diagnose: () => ({}) });
  t.after(() => m.panel.unmount());
  for (const step of [null, {}, { name: "tcp", status: "unknown" }, { name: "tcp", status: "ok", detail: {} }]) {
    await diagStart(m);
    const { endpoint } = cmds(m, "diagnose").at(-1).args;
    sendDiagnosis(m, { endpoint, steps: [{ name: "tls", status: "ok" }, step, { name: "trust", status: "ok" }] });
    assert.equal(role(m, "diag-pending"), null);
    assert.match(txt(role(m, "verdict")), /not confirmed/);
    assert.ok(role(m, "diagnosis").querySelector('[data-action="recheck"]'));
  }
});

test("a closed panel never issues a check after its listener becomes ready", async t => {
  const m = await mountWithPendingCheckListener(t);
  await diagStart(m);
  m.panel.unmount();
  m.ready();
  await tick();
  assert.equal(cmds(m, "diagnose").length, 0);
});

for (const oldFirst of [true, false]) {
  test("overlapping checks for the same address keep the newest result, old first=" + oldFirst, async t => {
    const { env, at, timeout, retry, result, manual } = await retryAcrossPanels(t);
    await timeout();
    const previous = cmds(env, "diagnose").at(-1).args;
    await retry();
    result(true);
    manual.querySelector('[data-action="check"]').click();
    await tick();
    const current = cmds(env, "diagnose").at(-1).args;
    assert.equal(current.endpoint, previous.endpoint);
    const answer = (args, steps) => env.ipc.emit(env.ipc.EVENTS.diagnosis, { type: "diagnosis", ...args, steps });
    const failure = [{ name: "tcp", status: "failed" }];
    const success = pairedSteps();
    if (oldFirst) {
      answer(previous, failure);
      assert.ok(at("diag-pending"));
      assert.equal(at("verdict"), null);
    }
    answer(current, success);
    if (!oldFirst) answer(previous, failure);
    assert.match(txt(at("verdict")), /paired computer responded/i);
    assert.ok(Number.isSafeInteger(current.request_id) && current.request_id > 0);
    assert.notEqual(current.request_id, previous.request_id);
    answer(current, failure);
    assert.match(txt(at("verdict")), /paired computer responded/i);
  });
}

test("a connection check accepts only its own ID, endpoint and first result", async t => {
  const m = await mountWith({ diagnose: () => ({}) });
  t.after(() => m.panel.unmount());
  await diagStart(m);
  const { endpoint, request_id } = cmds(m, "diagnose").at(-1).args;
  const failure = { type: "diagnosis", endpoint, steps: [{ name: "tcp", status: "failed" }] };
  for (const wrong of [{}, { request_id: null }, { request_id: String(request_id) },
    { request_id: request_id + 1 }, { request_id, endpoint: "other.local:24832" }]) {
    m.ipc.emit(m.ipc.EVENTS.diagnosis, { ...failure, ...wrong });
    assert.ok(role(m, "diag-pending"));
  }
  m.ipc.emit(m.ipc.EVENTS.diagnosis, { ...failure, request_id, steps: [{ name: "tcp", status: "ok" }] });
  m.ipc.emit(m.ipc.EVENTS.diagnosis, { ...failure, request_id });
  assert.match(txt(role(m, "verdict")), /is reachable/);
});

test("a timed out connection check stays closed when its late result arrives", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const m = await mountWith({ diagnose: () => ({}) });
  t.after(() => m.panel.unmount());
  const manual = sec(m, "manual");
  manual.querySelector('[data-field="host"]').value = "desktop.local";
  manual.querySelector('[data-action="check"]').click();
  await new Promise(setImmediate);
  const request = cmds(m, "diagnose").at(-1).args;
  t.mock.timers.tick(30000);
  const retry = role(m, "diagnosis").querySelector('[data-action="recheck"]');
  const late = { ...request, steps: [{ name: "tls", status: "ok" }] };
  m.ipc.emit(m.ipc.EVENTS.diagnosis, late);
  assert.match(txt(role(m, "verdict")), /not confirmed/);
  assert.equal(role(m, "diagnosis").querySelector('[data-action="recheck"]'), retry);
  retry.click();
  await new Promise(setImmediate);
  m.ipc.emit(m.ipc.EVENTS.diagnosis, late);
  assert.ok(role(m, "diag-pending"));
});

async function pairingRegistration(t, readiness) {
  const { pairingRequests } = await lib("pairing");
  const env = await setupFake();
  env.ipc.useFake({ ...env.fake, handlers: {
    pairing_open() {}, pairing_close() {}, pair_with: () => ({ attempt: 11 }),
  } });
  const ctx = { ipc: { ...env.ipc, listen(name, callback, required) {
    const stop = env.ipc.listen(name, callback, required);
    stop.ready = readiness(required);
    return stop;
  } } };
  const doc = createDocument(["devices"]);
  const pair = pairingRequests(ctx, doc.querySelector('[data-panel="devices"]'));
  t.after(() => pair.stop());
  const start = () => pair.start({ type: "ip", value: "desk.local:24832" });
  return { env, pair, start };
}

test("pairing registration failure prevents a blind request and a retry resubscribes", async t => {
  let first = true;
  const { env, pair, start } = await pairingRegistration(t, required => {
    if (!required || !first) return Promise.resolve();
    first = false;
    return Promise.reject(new Error("internal listener failure"));
  });
  await assert.rejects(start(), /Pairing status is unavailable/);
  assert.equal(pair.pending(), false);
  assert.equal(cmds(env, "pair_with").length, 0);
  await start();
  assert.equal(cmds(env, "pair_with").length, 1);
  env.ipc.emit(env.ipc.EVENTS.pairing, { type: "pairing_result", attempt: 11, ok: true });
  assert.equal(pair.pending(), false);
});

test("pairing registration waits before opening a window and aborts after unmount", async t => {
  let ready;
  const { env, pair } = await pairingRegistration(t, () => new Promise(resolve => { ready = resolve; }));
  const open = pair.setWindow(true);
  await tick();
  assert.equal(cmds(env, "pairing_open").length, 0);
  pair.stop();
  ready();
  await open;
  assert.equal(cmds(env, "pairing_open").length, 0);
});

test("pairing registration timeout unlocks retry and never blocks closing a window", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let ready;
  const { env, pair, start } = await pairingRegistration(t, () => new Promise(resolve => { ready = resolve; }));
  await pair.setWindow(false);
  pair.syncWindow(false);
  assert.equal(cmds(env, "pairing_close").length, 1);
  const pending = start().then(() => null, e => e);
  await new Promise(setImmediate);
  t.mock.timers.tick(8000);
  await new Promise(setImmediate);
  const unlocked = !pair.pending();
  ready();
  assert.match((await pending)?.message ?? "", /Pairing status is unavailable/);
  assert.ok(unlocked);
  assert.equal(cmds(env, "pair_with").length, 0);
});

test("a remounted pairing panel never receives the old owner's callbacks", async t => {
  const { pairingRequests } = await lib("pairing");
  const env = await setupFake();
  let release;
  env.ipc.useFake({ ...env.fake, handlers: { pair_with: () => new Promise(r => { release = r; }) } });
  const ctx = { ipc: env.ipc };
  const doc = createDocument(["connect", "devices"]);
  const root = doc.querySelector('[data-panel="connect"]');
  const devices = pairingRequests(ctx, doc.querySelector('[data-panel="devices"]'));
  const old = pairingRequests(ctx, root);
  const calls = [];
  const pending = old.start({ type: "ip", value: "mac.local:24832" },
    () => calls.push("sent"), () => calls.push("finished"));
  await tick();
  old.stop();
  const active = pairingRequests(ctx, root, { onOtherPair: () => calls.push("cleared") });
  t.after(() => { active.stop(); devices.stop(); });
  release({ attempt: 8 });
  await pending;
  env.ipc.emit(env.ipc.EVENTS.pairing, { type: "pairing_result", attempt: 8, ok: false, why: "connection_timeout" });
  assert.deepEqual(calls, ["cleared"]);
  assert.equal(active.pending(), false);
});

test("a remounted pairing panel keeps its listener when the old instance stops twice", async t => {
  const { pairingRequests } = await lib("pairing");
  const env = await setupFake();
  env.ipc.useFake({ ...env.fake, handlers: { pair_with: () => ({ attempt: 9 }) } });
  const ctx = { ipc: env.ipc };
  const doc = createDocument(["connect", "devices"]);
  const root = doc.querySelector('[data-panel="connect"]');
  const devices = pairingRequests(ctx, doc.querySelector('[data-panel="devices"]'));
  const old = pairingRequests(ctx, root);
  old.stop();
  const active = pairingRequests(ctx, root);
  t.after(() => { active.stop(); devices.stop(); });
  old.stop();
  await old.start({ type: "ip", value: "old.local:24832" });
  await active.start({ type: "ip", value: "new.local:24832" });
  assert.deepEqual(cmds(env, "pair_with").map(c => c.args.endpoint.value), ["new.local:24832"]);
});

test("Network clears its last check while retrying and after the new command fails", async t => {
  let reject;
  let first = true;
  const m = await mountWith({ diagnose() {}, pair_with() {
    if (first) { first = false; return { attempt: 1 }; }
    return new Promise((_, fail) => { reject = fail; });
  } });
  t.after(() => m.panel.unmount());
  const manual = sec(m, "manual");
  manual.querySelector('[data-field="host"]').value = "192.168.1.20";
  const pair = manual.querySelector('[data-action="pair"]');
  pair.click();
  await tick();
  m.ipc.emit(m.ipc.EVENTS.pairing, { type: "pairing_result", attempt: 1, ok: false, why: "connection_timeout" });
  await tick();
  const old = { ...cmds(m, "diagnose").at(-1).args, steps: [{ name: "tcp", status: "failed" }] };
  m.ipc.emit(m.ipc.EVENTS.diagnosis, old);
  assert.match(txt(role(m, "verdict")), /Could not reach/);
  pair.click();
  await tick();
  assert.ok(role(m, "diagnosis").hidden);
  assert.match(txt(role(m, "status")), /Sending pairing request/);
  reject({ message: "Try a different address." });
  await tick();
  m.ipc.emit(m.ipc.EVENTS.diagnosis, old);
  assert.ok(role(m, "diagnosis").hidden);
  assert.equal(txt(role(m, "error")), "Try a different address.");
});

test("a retry from Network clears the matching Devices alert and leaves unrelated messages alone", async t => {
  const { env, devices, manual, host, at, result, notices } = await retryAcrossPanels(t);
  devices.hidden = true;
  const status = devices.querySelector("[data-device-status]");
  const pair = manual.querySelector('[data-action="pair"]');
  pair.click();
  await tick();
  result(false, "target_window_closed");
  assert.match(status.textContent, /isn’t accepting requests/);
  assert.ok([...notices.values()].some(text => /isn’t accepting requests/.test(text)));
  host.value = "192.168.1.25";
  host.dispatch("input");
  pair.click();
  assert.match(status.textContent, /isn’t accepting requests/);
  await tick();
  result(false, "connection_timeout");
  assert.match(status.textContent, /timed out/);
  assert.ok([...notices.values()].some(text => /timed out/.test(text)));
  pair.click();
  assert.match(at("status").textContent, /Sending pairing request/);
  assert.equal(status.textContent, "");
  assert.equal(notices.size, 0);
  await tick();
  assert.equal(cmds(env, "pair_with").length, 3);
  result(true, null);
  assert.equal(status.textContent, "Pairing succeeded");
});

test("a new request preserves a newer Devices connection error", async t => {
  const { env, devices, panel, manual, timeout, notices } = await retryAcrossPanels(t);
  devices.hidden = true;
  panel.update({ ...env.raw.state, pairing: {} });
  await timeout();
  devices.querySelector('[data-action="connect"]').click();
  await tick();
  const status = devices.querySelector("[data-device-status]");
  assert.match(status.textContent, /unavailable/);
  manual.querySelector('[data-action="pair"]').click();
  assert.match(status.textContent, /unavailable/);
  assert.equal(notices.size, 1);
});

test("a retry from the list clears the previous message and diagnosis, including late replies", async t => {
  const { env, at, timeout, late, retry, result } = await retryAcrossPanels(t);
  for (const [ok, why] of [[true, null], [false, "rejected"], [false, "target_window_closed"],
    [false, "expired"], [false, "access_changed"]]) {
    await timeout();
    if (!ok) late();
    const count = cmds(env, "diagnose").length;
    await retry();
    assert.ok(at("error").hidden);
    result(ok, why);
    late();
    assert.equal(at("diagnosis").hidden, true);
    assert.doesNotMatch(at("error").textContent, /timed out/);
    assert.equal(at("error").hidden, ok);
    assert.equal(at("status").hidden, !ok);
    assert.equal(cmds(env, "diagnose").length, count);
  }
});

test("a late check during a retry cannot contradict its decision", async t => {
  const { env, at, timeout, retry, result, host, late } = await retryAcrossPanels(t);
  await timeout();
  await retry();
  host.closest("details").querySelector('[data-action="check"]').click();
  await tick();
  assert.ok(at("diag-pending"));
  assert.equal(cmds(env, "diagnose").length, 2);
  result(false, "rejected");
  late();
  assert.ok(at("diagnosis").hidden);
});

test("an unknown pairing reason cannot trigger a network check or leak details", async t => {
  let attempt = 0;
  const m = await mountWith({ pair_with: () => ({ attempt: ++attempt }), diagnose() {} });
  t.after(() => m.panel.unmount());
  const manual = sec(m, "manual");
  manual.querySelector('[data-field="host"]').value = "192.168.1.20";
  for (const why of [null, undefined, "private_detail", "constructor", { code: "failed" }, ["failed"]]) {
    manual.querySelector('[data-action="pair"]').click();
    await tick();
    m.ipc.emit(m.ipc.EVENTS.pairing, { type: "pairing_result", attempt, ok: false, why });
    assert.match(role(m, "error").textContent, /^Could not pair with 192\.168\.1\.20:24832\..*Check.*connection/);
    assert.equal(cmds(m, "diagnose").length, 0);
    assert.ok(role(m, "diagnosis").hidden);
  }
});

test("the first result before pair_with returns remains final on both panels", async t => {
  const { at, devices, result, retry } = await retryAcrossPanels(t);
  await retry(0, () => { result(false, "rejected"); result(true); });
  assert.equal(devices.querySelector("[data-device-status]").textContent, "Pairing was declined.");
  assert.ok(at("diagnosis").hidden);
  assert.equal(at("error").textContent, "Pairing was declined.");
});

test("a duplicate terminal event cannot replace a newer pairing decision", async t => {
  const { timeout, retry, result, devices } = await retryAcrossPanels(t);
  await timeout();
  await retry();
  result(true);
  result(false, "connection_timeout", 1);
  assert.equal(devices.querySelector('[data-device-status]').textContent, "Pairing succeeded");
});

for (const open of [true, false]) {
  for (const outcome of ["success", "failure"]) {
    test("an unanswered pairing window command permits one explicit retry " + open + " late " + outcome, async t => {
      const cmd = open ? "pairing_open" : "pairing_close";
      const notices = [], replies = [];
      const m = await mountWith({
        [cmd]: () => new Promise((resolve, reject) => replies.push({ resolve, reject })),
      }, { notify: message => notices.push(message) });
      t.after(() => m.panel.unmount());
      const update = available => m.panel.update({ ...m.raw.state,
        pairing: { open_until: available ? Date.now() + 60000 : null, attempts_left: 3 } });
      update(!open);
      t.mock.timers.enable({ apis: ["setTimeout"] });
      const button = sec(m, "me").querySelector(open ? '[data-action="pairing-open"]' : '[data-action="pairing-close"]');
      button.click();
      await new Promise(setImmediate);
      t.mock.timers.tick(4999);
      button.click();
      await new Promise(setImmediate);
      assert.equal(replies.length, 1);
      assert.equal(button.getAttribute("aria-disabled"), "true");
      t.mock.timers.tick(1);
      await new Promise(setImmediate);
      assert.equal(replies.length, 1);
      assert.match(notices[0] ?? "", /Could not confirm whether this computer accepts requests/);
      assert.ok(!button.hasAttribute("aria-disabled"));
      button.click();
      button.click();
      await new Promise(setImmediate);
      assert.equal(replies.length, 2);
      if (outcome === "success") replies[0].resolve();
      else replies[0].reject(new Error("private stale failure"));
      await new Promise(setImmediate);
      assert.equal(button.getAttribute("aria-disabled"), "true");
      assert.equal(notices.length, 1);
      update(open);
      replies[1].resolve();
      await new Promise(setImmediate);
      t.mock.timers.tick(6000);
      assert.equal(notices.length, 1);
      assert.equal(cmds(m, cmd).length, 2);
      assert.equal(cmds(m, open ? "pairing_close" : "pairing_open").length, 0);
      assert.doesNotMatch(m.root.textContent, /private stale/);
      assert.ok(!button.hasAttribute("aria-disabled"));
    });
  }
}

test("an unconfirmed pairing window can be retried without automatically opening it again", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const notices = [];
  const m = await mountWith({ pairing_open() {} }, { notify: message => notices.push(message) });
  t.after(() => m.panel.unmount());
  m.panel.update({ ...m.raw.state, pairing: { open_until: null } });
  const allow = sec(m, "me").querySelector('[data-action="pairing-open"]');
  allow.click();
  await new Promise(setImmediate);
  assert.equal(allow.getAttribute("aria-disabled"), "true");
  t.mock.timers.tick(5000);
  assert.equal(cmds(m, "pairing_open").length, 1);
  assert.match(notices[0], /Could not confirm whether this computer accepts requests/);
  assert.ok(!allow.hasAttribute("aria-disabled"));
  allow.click();
  assert.equal(cmds(m, "pairing_open").length, 2);
});

test("this computer accepts requests only on request, and mounting the page sends nothing else", async () => {
  const shown = [];
  const m = await mountWith({ lan_browse: () => ({}), pairing_open: () => ({}), pairing_close: () => ({}) }, { os: "macos", show: (...args) => shown.push(args) });
  await tick();
  assert.deepEqual(m.ipc.calls(), [{ cmd: "lan_browse", args: { on: true } }]);
  const s = structuredClone(m.raw.state);
  s.pairing = { open_until: null, attempts_left: 0, closed_reason: null };
  m.panel.update(s);
  const me = sec(m, "me");
  const allow = me.querySelector('[data-action="pairing-open"]');
  const stop = me.querySelector('[data-action="pairing-close"]');
  assert.equal(me.querySelector('[data-role="pairing-hint"]').hidden, false);
  assert.equal(me.querySelector('[data-role="pairing-open"]').hidden, true);
  assert.ok(!allow.hidden && stop.hidden && !allow.hasAttribute("disabled"));
  allow.click();
  await tick();
  assert.deepEqual(cmds(m, "pairing_open"), [{ cmd: "pairing_open", args: undefined }]);
  // jendela terbuka
  s.pairing.open_until = Date.now() + 60_000;
  m.panel.update(structuredClone(s));
  assert.equal(txt(me.querySelector('[data-role="pairing-open"]')), `Ready. The other computer sees this one as ${s.me.name}.`);
  assert.ok(allow.hidden && !stop.hidden);
  assert.equal(txt(stop), "Stop");
  stop.click();
  await tick();
  assert.equal(cmds(m, "pairing_close").length, 1);
  m.panel.update({ ...s, pairing: { open_until: null, closed_reason: "expired", awaiting_decision: true } });
  assert.ok(allow.hidden && stop.hidden);
  assert.match(txt(me.querySelector('[data-role="pairing-open"]')), /pairing code/i);
  allow.click();
  assert.equal(cmds(m, "pairing_open").length, 1);
  // koneksi masuk mati
  s.pairing.open_until = null;
  s.me.listening = false;
  m.panel.update(structuredClone(s));
  assert.match(txt(me.querySelector('[data-role="listening-off"]')), /Incoming connections are off.*Settings.*still connect/);
  assert.equal(me.querySelector('[data-role="listening-off"]').hidden, false);
  assert.ok(allow.hasAttribute("disabled"));
  me.querySelector('[data-action="settings"]').click();
  assert.deepEqual(shown, [["settings", { listening: true }]]);
  m.panel.unmount();
});

test("Windows receiver help follows the listening port and network backend", async t => {
  const m = await mountWith({}, { os: "windows" });
  t.after(() => m.panel.unmount());
  const s = structuredClone(m.raw.state);
  s.backends = { session: "windows" };
  s.me.listening = true;
  s.me.port = 24999;
  m.panel.update(s);
  const help = role(m, "firewall-help");
  assert.equal(help.hidden, false);
  assert.match(txt(help.querySelector("p")), /Windows Firewall.*TCP port 24999.*UDP port 5353/);
  m.panel.update({ ...s, me: { ...s.me, listening: false } });
  assert.equal(help.hidden, true);
  m.panel.update({ ...s, backends: { session: "macos" } });
  assert.equal(help.hidden, true);
});

test("pairing timeout diagnoses the endpoint and a successful retry clears the stale failure", async t => {
  let attempt = 0;
  const m = await mountWith({ diagnose: () => ({}), pair_with: () => ({ attempt: ++attempt }) });
  t.after(() => m.panel.unmount());
  const man = sec(m, "manual");
  const endpoint = "192.168.1.20:24832";
  man.querySelector('[data-field="host"]').value = endpoint;
  const pair = man.querySelector('[data-action="pair"]');
  pair.click();
  await tick();
  m.ipc.emit(m.ipc.EVENTS.pairing, { type: "pairing_result", attempt, ok: false, why: "connection_timeout" });
  assert.match(txt(role(m, "error")), /timed out before a code appeared/);
  assert.deepEqual(cmds(m, "diagnose").map(c => c.args.endpoint), [endpoint]);
  const failure = { endpoint, steps: [{ name: "tcp", status: "failed", code: "timeout" }] };
  sendDiagnosis(m, failure);
  assert.equal(role(m, "verdict").getAttribute("data-state"), "failed");
  pair.click();
  await tick();
  m.ipc.emit(m.ipc.EVENTS.pairing, { type: "pairing_result", attempt, ok: true });
  sendDiagnosis(m, failure);
  assert.equal(role(m, "diagnosis").hidden, true);
  assert.equal(txt(role(m, "status")), "Paired.");
});

test("a new pairing decision clears an earlier network failure without starting another check", async t => {
  let attempt = 0;
  const m = await mountWith({ diagnose: () => ({}), pair_with: () => ({ attempt: ++attempt }) });
  t.after(() => m.panel.unmount());
  const man = sec(m, "manual");
  const endpoint = "192.168.1.20:24832";
  man.querySelector('[data-field="host"]').value = endpoint;
  const failure = { endpoint, steps: [{ name: "tcp", status: "failed", code: "timeout" }] };
  const tryPair = async why => {
    man.querySelector('[data-action="pair"]').click();
    await tick();
    m.ipc.emit(m.ipc.EVENTS.pairing, { type: "pairing_result", attempt, ok: false, why });
  };
  for (const [why, message] of [["rejected", /declined/], ["closed", /too late.*Connect a computer/],
    ["attempts_exhausted", /No attempts left.*Connect a computer/], ["target_window_closed", /isn’t accepting requests/],
    ["expired", /code expired/], ["access_changed", /changed access/], ["gagal_simpan", /save the pairing/]]) {
    await tryPair("connection_timeout");
    sendDiagnosis(m, failure);
    assert.equal(role(m, "verdict").getAttribute("data-state"), "failed");
    const checks = cmds(m, "diagnose").length;
    await tryPair(why);
    sendDiagnosis(m, failure);
    assert.match(txt(role(m, "error")), message, why);
    assert.equal(role(m, "diagnosis").hidden, true, why);
    assert.equal(cmds(m, "diagnose").length, checks, why);
  }
});

test("connection errors do not look up inherited names or stringify structured details", () => {
  for (const code of ["constructor", "__proto__", "toString", ["alamat_manual_penuh"], null]) {
    assert.equal(connect.errorText({ code, message: "Try another address." }), "Try another address.");
    assert.equal(connect.errorText({ code }), "Could not complete the request. Try again.");
  }
  assert.equal(connect.errorText({ message: {} }), "Could not complete the request. Try again.");
});

test("pairing_result: sukses, jendela target tertutup, dan gagal lain memicu diagnosis", async () => {
  let attempt = 10;
  const m = await mountWith({ diagnose: () => ({}), pair_with: () => ({ attempt: ++attempt }) });
  const man = sec(m, "manual");
  const result = (extra) => m.ipc.emit(m.ipc.EVENTS.pairing, { type: "pairing_result", attempt, ok: false, peer: null, why: "failed", ...extra });
  const pairNow = async () => { man.querySelector('[data-action="pair"]').click(); await tick(); };
  man.querySelector('[data-field="host"]').value = "10.0.0.2";

  await pairNow();
  assert.match(txt(role(m, "status")), /^Pairing request sent\. If no code appears, select Connect a computer on the other computer/);
  result({ attempt: 999 }); // percobaan lain (mis. dari panel Devices): diabaikan
  assert.equal(role(m, "error").hidden, true);
  result({ why: "target_window_closed" });
  assert.equal(txt(role(m, "error")), "The other computer isn’t accepting requests. Select Connect a computer there, then try again.");
  assert.equal(role(m, "status").hidden, true);
  assert.equal(cmds(m, "diagnose").length, 0);

  await pairNow();
  result({ why: "expired" });
  assert.match(txt(role(m, "error")), /pairing code expired.*Connect a computer.*new code/);
  assert.equal(cmds(m, "diagnose").length, 0);

  await pairNow();
  result({ why: "access_changed" });
  assert.match(txt(role(m, "error")), /Pairing stopped.*access/);
  assert.equal(cmds(m, "diagnose").length, 0);

  await pairNow();
  result({ why: "gagal_simpan" });
  assert.match(txt(role(m, "error")), /save the pairing.*storage/i);
  assert.equal(cmds(m, "diagnose").length, 0);

  await pairNow();
  result({});
  assert.equal(txt(role(m, "error")), "Could not pair with 10.0.0.2:24832.");
  assert.equal(role(m, "status").hidden, true);
  expectCheck(m, "10.0.0.2:24832");
  assert.equal(sec(m, "manual").querySelector("details").hasAttribute("open"), true);
  result({}); // hasil ganda untuk percobaan yang sama: tidak mendiagnosis lagi
  assert.equal(cmds(m, "diagnose").length, 1);

  await pairNow();
  result({ ok: true, why: null });
  assert.equal(txt(role(m, "status")), "Paired.");
  assert.equal(role(m, "error").hidden, true);

  // sesudah unmount pendengar dilepas
  await pairNow();
  m.panel.unmount();
  result({});
  assert.equal(cmds(m, "diagnose").length, 1);
});

test("pairing_result untuk formulir manual yang dilipat membukanya kembali", async () => {
  const m = await mountWith({ pair_with: () => ({ attempt: 3 }) });
  const man = sec(m, "manual");
  man.querySelector('[data-field="host"]').value = "10.0.0.2";
  man.querySelector('[data-action="pair"]').click();
  await tick();
  man.querySelector("details").removeAttribute("open");
  m.ipc.emit(m.ipc.EVENTS.pairing, { type: "pairing_result", attempt: 3, ok: false, peer: null, why: "rejected" });
  assert.equal(txt(role(m, "error")), "Pairing was declined.");
  assert.equal(man.querySelector("details").hasAttribute("open"), true);
});

test("terpasang: peer terakhir daring saat fokus di barisnya -> fokus pindah ke judul LAN yang terlihat", async () => {
  Element.prototype.focus = function () { this.ownerDocument.activeElement = this; };
  try {
    const m = await mountWith({});
    const s = structuredClone(m.raw.state);
    m.panel.update(s);
    const doc = m.root.ownerDocument;
    doc.activeElement = sec(m, "paired").querySelector('[data-action="connect"]');
    for (const p of s.peers) p.online = true;
    m.panel.update(structuredClone(s));
    assert.equal(sec(m, "paired").hidden, true);
    assert.equal(doc.activeElement?.textContent, "Computers on this network");
    m.panel.unmount();
  } finally {
    delete Element.prototype.focus;
  }
});

test("reconnect keeps focus and one pending request as addresses and connection states change", async t => {
  let reject;
  const m = await mountWith({
    peer_connect: () => new Promise((_, fail) => { reject = fail; }),
    peer_disconnect: () => ({}),
  });
  const doc = m.root.ownerDocument;
  Element.prototype.focus = function () { doc.activeElement = this; };
  t.after(() => { delete Element.prototype.focus; m.panel.unmount(); });
  const s = structuredClone(m.raw.state);
  const peer = s.peers.find(p => !p.online);
  const update = () => m.panel.update(structuredClone(s));
  const field = action => sec(m, "paired").querySelector(`[data-action="${action}"]`);
  update();
  const details = () => sec(m, "paired").querySelector("details");
  details().setAttribute("open", "");
  details().querySelector("summary").focus();
  peer.addresses = ["last:192.168.0.27:24832"];
  update();
  assert.equal(doc.activeElement, details().querySelector("summary"));
  assert.equal(details().hasAttribute("open"), true);
  field("connect").focus();
  field("connect").click();
  peer.addresses.push("last:100.80.0.17:24832");
  update();
  assert.equal(doc.activeElement, field("connect"));
  assert.equal(field("connect").getAttribute("aria-busy"), "true");
  field("connect").click();
  assert.equal(cmds(m, "peer_connect").length, 1);
  peer.connecting = true;
  update();
  assert.equal(doc.activeElement, field("disconnect"));
  let repeated = false;
  field("disconnect").dispatch("keydown", { key: "Enter", repeat: true, preventDefault() { repeated = true; } });
  assert.equal(repeated, true);
  field("disconnect").click();
  assert.equal(cmds(m, "peer_disconnect").length, 1);
  reject(new Error("retired request"));
  await tick();
  assert.doesNotMatch(m.root.querySelector('[data-role="error"]').textContent, /retired request/);
  peer.connecting = false;
  update();
  assert.equal(doc.activeElement, field("connect"));
  assert.equal(field("connect").hasAttribute("aria-disabled"), false);
  peer.online = true;
  update();
  assert.equal(doc.activeElement?.textContent, "Computers on this network");
});

test("Editing an address clears the verdict and ignores delayed results for the old address", async t => {
  let rejectFirst;
  const m = await mountWith({ diagnose: ({ endpoint }) => endpoint.startsWith("192.")
    ? new Promise((_, reject) => { rejectFirst = reject; }) : {} });
  t.after(() => m.panel.unmount());
  const result = endpoint => sendDiagnosis(m, {
    type: "diagnosis", endpoint, steps: [{ name: "tcp", status: "ok" }],
  });
  await diagStart(m);
  result("192.168.1.20:24832");
  assert.match(txt(role(m, "verdict")), /reachable/);
  const host = sec(m, "manual").querySelector('[data-field="host"]');
  host.value = "10.0.0.2";
  host.dispatch("input");
  assert.ok(role(m, "diagnosis").hidden);
  assert.equal(role(m, "verdict"), null);
  result("192.168.1.20:24832");
  assert.ok(role(m, "diagnosis").hidden);
  await diagStart(m, host.value);
  rejectFirst({ message: "Old request failed" });
  await tick();
  result("10.0.0.2:24832");
  assert.match(txt(role(m, "verdict")), /10\.0\.0\.2:24832 is reachable/);
  assert.ok(role(m, "error").hidden);
  m.panel.update({ ...m.raw.state, me: { ...m.raw.state.me, port: 24999 } });
  assert.ok(role(m, "diagnosis").hidden);
});

test("a late Enter from the input method keeps the address until a fresh press", async t => {
  const m = await mountVis({ pair_with: () => ({ attempt: 701 }) });
  t.after(() => m.panel.unmount());
  const host = sec(m, "manual").querySelector('[data-field="host"]');
  host.value = "192.0.2.15";
  host.dispatch("input");
  host.dispatch("compositionend", { timeStamp: 306 });
  host.dispatch("keydown", { key: "Enter", timeStamp: 281 });
  await tick();
  assert.equal(cmds(m, "pair_with").length, 0);
  assert.equal(host.value, "192.0.2.15");
  host.dispatch("blur");
  host.dispatch("focus");
  host.dispatch("keydown", { key: "Enter", timeStamp: 306 });
  await tick();
  assert.deepEqual(cmds(m, "pair_with").map(c => c.args.endpoint.value), ["192.0.2.15:24832"]);
});

test("Pairing is guarded until the matching result across manual input and rediscovery", async t => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  t.after(() => m.panel.unmount());
  const state = structuredClone(m.raw.state);
  m.panel.update(state);
  const host = sec(m, "manual").querySelector('[data-field="host"]');
  host.value = "10.0.0.2";
  for (const event of [{ isComposing: true }, { keyCode: 229 }, { repeat: true }, { defaultPrevented: true }]) {
    host.dispatch("keydown", { key: "Enter", ...event });
  }
  await tick();
  assert.equal(cmds(m, "pair_with").length, 0);
  host.dispatch("keydown", { key: "Enter" });
  sec(m, "manual").querySelector('[data-action="pair"]').click();
  await tick();
  m.ipc.emit(m.ipc.EVENTS.pairing, { type: "pairing_result", attempt: 999, ok: false });
  state.candidates[0].name += " updated";
  m.panel.update(state);
  const pairs = m.root.querySelectorAll('[data-action="pair"]');
  assert.ok(pairs.length > 1);
  for (const b of pairs) {
    assert.equal(b.getAttribute("aria-disabled"), "true");
    b.click();
  }
  await tick();
  assert.equal(cmds(m, "pair_with").length, 1);
  assert.ok(role(m, "error").hidden);
  completePair(m);
  assert.equal(txt(role(m, "status")), "Paired.");
  assert.ok(role(m, "error").hidden);
  const candidate = sec(m, "lan").querySelector('[data-action="pair"]');
  assert.ok(!candidate.hasAttribute("aria-disabled"));
  candidate.click();
  host.dispatch("keydown", { key: "Enter" });
  await tick();
  assert.equal(cmds(m, "pair_with").length, 2);
  assert.equal(cmds(m, "pair_with").at(-1).args.endpoint.value, "192.168.1.31:24832");
});

test("A delayed result for a different address cannot repopulate the edited manual form", async t => {
  const m = await mountWith({ pair_with: () => ({ attempt: 3 }) });
  t.after(() => m.panel.unmount());
  const host = sec(m, "manual").querySelector('[data-field="host"]');
  host.value = "10.0.0.1";
  host.dispatch("keydown", { key: "Enter" });
  await tick();
  host.value = "10.0.0.2";
  host.dispatch("input");
  m.ipc.emit(m.ipc.EVENTS.pairing, { type: "pairing_result", attempt: 3, ok: false, why: "failed" });
  assert.ok(role(m, "error").hidden && role(m, "status").hidden && role(m, "diagnosis").hidden);
  assert.equal(cmds(m, "diagnose").length, 0);
});

test("pairing_result yang tiba sebelum jawaban pair_with tetap diproses", async () => {
  let release;
  const m = await mountWith({ pair_with: () => new Promise((r) => { release = () => r({ attempt: 7 }); }) });
  sec(m, "manual").querySelector('[data-field="host"]').value = "10.0.0.2";
  sec(m, "manual").querySelector('[data-action="pair"]').click();
  await tick();
  m.ipc.emit(m.ipc.EVENTS.pairing, { type: "pairing_result", attempt: 7, ok: false, peer: null, why: "target_window_closed" });
  release();
  await tick();
  assert.match(txt(role(m, "error")), /isn’t accepting requests/);
  assert.equal(role(m, "status").hidden, true);
});

test("pair_with menolak alamat_manual_penuh dari baris LAN -> LIMIT_MESSAGE", async () => {
  const m = await mountWith({ pair_with: () => { throw { code: "alamat_manual_penuh", message: "mentah" }; } });
  m.panel.update(m.raw.state);
  sec(m, "lan").querySelector('[data-action="pair"]').click();
  await tick();
  assert.equal(txt(role(m, "error")), LIMIT_MESSAGE);
});

test("Find devices can retry an unavailable adapter without enabling it or reopening a hidden panel", async t => {
  let calls = 0;
  const m = await mountVis({ ble_browse: ({on}) => {
    if (on && ++calls === 1) throw {code:"ble", message:"Check the adapter and Bluetooth access."};
  } });
  t.after(() => m.panel.unmount());
  const s = structuredClone(m.s);
  s.support = [{os:"windows", route:"ble", status:"pending-validation"}];
  s.backends = {session:"windows", ble:false, radio:null};
  m.panel.update(s);
  const scan = bleSec(m).querySelector('[data-action="ble-scan"]');
  const error = bleSec(m).querySelector('[data-role="ble-error"]');
  assert.deepEqual(bleOnOff(m), []);
  scan.click();
  await tick();
  m.panel.update(s);
  assert.equal(scan.getAttribute("aria-pressed"), "false");
  assert.match(txt(error), /Check the adapter/);
  scan.click();
  await tick();
  m.panel.update(s);
  assert.equal(scan.getAttribute("aria-pressed"), "true");
  s.backends = {...s.backends, ble:true, radio:{scan:"active", scan_id:1, advertising:"active"}};
  m.panel.update(s);
  m.root.setAttribute("hidden", "");
  await tick();
  assert.deepEqual(bleOnOff(m), [true, true, false]);
  assert.ok(error.hidden);
  assert.equal(cmds(m, "settings_set").length + cmds(m, "app_relaunch").length, 0);
});

test("Tailscale checks cannot overlap and acknowledge results even when the status is unchanged", async t => {
  const m = await mountWith({ tailscale_probe: () => ({}) });
  t.after(() => m.panel.unmount());
  const s = structuredClone(m.raw.state);
  const running = s.me.tailscale.state;
  s.discovery = { tailscale_revision: 3, tailscale_checking: false };
  m.panel.update(s);
  const check = sec(m, "tailscale").querySelector('[data-action="ts-probe"]');
  check.click();
  check.click();
  await tick();
  assert.equal(cmds(m, "tailscale_probe").length, 1);
  assert.equal(check.getAttribute("aria-disabled"), "true");
  assert.match(txt(role(m, "ts-result")), /Checking/);
  m.panel.update(s);
  check.click();
  assert.equal(cmds(m, "tailscale_probe").length, 1);
  s.discovery = { tailscale_revision: 4, tailscale_checking: false };
  m.panel.update(s);
  assert.equal(s.me.tailscale.state, running);
  assert.match(txt(role(m, "ts-result")), /Check complete/);
  assert.equal(check.hasAttribute("aria-disabled"), false);
  s.discovery = { tailscale_revision: 4, tailscale_checking: true };
  m.panel.update(s);
  check.click();
  assert.equal(cmds(m, "tailscale_probe").length, 1);
  s.discovery = { tailscale_revision: 5, tailscale_checking: false };
  m.panel.update(s);
  check.click();
  assert.equal(cmds(m, "tailscale_probe").length, 2);
});

test("failed Tailscale checks can be retried in place", async t => {
  const m = await mountWith({ tailscale_probe: () => { throw { message: "Could not run Tailscale." }; } });
  t.after(() => m.panel.unmount());
  const check = sec(m, "tailscale").querySelector('[data-action="ts-probe"]');
  check.click();
  await tick();
  assert.match(txt(role(m, "ts-result")), /Could not run/);
  assert.equal(check.hasAttribute("aria-disabled"), false);
  check.click();
  assert.equal(cmds(m, "tailscale_probe").length, 2);
});

test("interrupted discovery is visible and a new LAN search requests a fresh subscription", async t => {
  const m = await mountWith({ lan_browse: () => ({}) });
  t.after(() => m.panel.unmount());
  await tick();
  const empty = { ...m.raw.state, candidates: [], discovery: { lan_interrupted: true } };
  m.panel.update(empty);
  const retry = sec(m, "lan").querySelector('[data-action="lan-retry"]');
  assert.equal(retry.hidden, false);
  assert.match(txt(role(m, "lan-error")), /stopped/i);
  assert.ok(role(m, "lan-empty").closest("[hidden]"));
  retry.click();
  await tick();
  assert.deepEqual(cmds(m, "lan_browse").at(-1).args, { on: true, refresh: true });
  m.panel.update({ ...empty, discovery: { lan_interrupted: false } });
  assert.equal(retry.hidden, true);
  assert.ok(!role(m, "lan-empty").closest("[hidden]"));
  m.panel.update(empty);
  assert.equal(retry.hidden, false);
  m.panel.update({ ...empty, discovery: { lan_interrupted: false } });
  assert.equal(retry.hidden, true, "background recovery even without candidates");
});

test("large Tailscale results keep the chosen address across pages and exclude a stale row", async t => {
  const m = await mountVis({ pair_with: () => ({ attempt: 801 }) });
  t.after(() => m.panel.unmount());
  const s = m.s;
  s.candidates = Array.from({ length: 256 }, (_, i) => ({
    source: "tailscale", name: i === 247 ? "Office" : "Studio",
    addresses: [`100.64.${Math.floor(i / 128)}.${i % 128 + 1}`, `node-${i}.office.ts.net`],
  }));
  m.panel.update(s);
  const rows = () => sec(m, "tailscale").querySelectorAll("[data-candidate]");
  const search = sec(m, "tailscale").querySelector('[data-action="search-tailscale"]');
  const next = sec(m, "tailscale").querySelector('[data-action="next-tailscale"]');
  assert.equal(rows().length, 10);
  const old = rows()[2].querySelector('[data-action="pair"]');
  next.click();
  assert.equal(txt(sec(m, "tailscale").querySelector('[data-range="tailscale"]')), "11–20 of 256");
  old.click();
  search.value = "NODE-247.";
  search.dispatch("input");
  assert.equal(rows().length, 1);
  const selected = rows()[0].querySelector("select");
  selected.value = "node-247.office.ts.net";
  selected.dispatch("change");
  s.candidates[254].name = "Updated";
  m.panel.update(s);
  assert.ok(rows()[0].querySelector("select") === selected, "a change off the page keeps the active picker");
  search.value = "missing";
  search.dispatch("input");
  assert.equal(rows().length, 0);
  assert.equal(txt(sec(m, "tailscale").querySelector('[data-range="tailscale"]')), "No matches");
  for (const event of [{ isComposing: true }, { keyCode: 229 }, { repeat: true }, { defaultPrevented: true }]) {
    search.dispatch("keydown", { key: "Escape", ...event });
    assert.equal(search.value, "missing");
    assert.equal(rows().length, 0);
  }
  search.dispatch("compositionend", { timeStamp: 405 });
  search.dispatch("keydown", { key: "Escape", timeStamp: 390 });
  assert.equal(search.value, "missing");
  assert.equal(rows().length, 0);
  search.dispatch("keyup", { key: "Escape", timeStamp: 400 });
  search.dispatch("keydown", { key: "Escape", timeStamp: 403 });
  assert.equal(rows().length, 10);
  search.value = "Office";
  search.dispatch("input");
  search.value = "node-247.";
  search.dispatch("input");
  assert.equal(rows()[0].querySelector("select").value, "node-247.office.ts.net");
  rows()[0].querySelector('[data-action="pair"]').click();
  search.dispatch("keydown", { key: "Escape" });
  assert.ok(rows().every(r => r.querySelector('[data-action="pair"]').getAttribute("aria-disabled") === "true"));
  await tick();
  assert.deepEqual(cmds(m, "pair_with").map(c => c.args.endpoint.value), ["node-247.office.ts.net:24832"]);
});

test("Bluetooth ends an empty search and offers a retry without discarding visible results", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const m = await mountVis();
  t.after(() => m.panel.unmount());
  const scan = bleSec(m).querySelector('[data-action="ble-scan"]');
  m.s.candidates = [];
  m.panel.update(m.s);
  scan.click();
  await new Promise(setImmediate);
  t.mock.timers.tick(60000);
  await new Promise(setImmediate);
  assert.deepEqual(bleOnOff(m), [true, false]);
  assert.match(txt(role(m, "ble-status")), /No computers found over Bluetooth/);
  assert.equal(txt(scan), "Find computers");
  scan.click();
  await new Promise(setImmediate);
  m.s.candidates = [{ name: "Studio", source: "ble", ble_id: "station-a", addresses: [] }];
  m.panel.update(m.s);
  t.mock.timers.tick(60000);
  assert.equal(txt(scan), "Stop searching");
  assert.deepEqual(bleOnOff(m), [true, false, true]);
  m.root.setAttribute("hidden", "");
  await new Promise(setImmediate);
  t.mock.timers.tick(120000);
  assert.deepEqual(bleOnOff(m), [true, false, true, false]);
  assert.ok(role(m, "ble-status").hidden);
});

for (const ending of ["timeout", "off", "active", "stopped", "failed"]) {
  test("Bluetooth incoming retry cannot switch on listening or change the port " + ending, async t => {
    let release;
    const m = await mountVis({ retry_listening: () => new Promise((_, reject) => { release = reject; }) });
    const s = m.s;
    s.support = [{ os: "macos", route: "ble", status: "pending-validation" }];
    s.me.listening = s.settings.listening = true;
    s.backends = { session: "macos", ble: true, radio: { scan_id: 3, scan: "idle", advertising: "unavailable" } };
    m.panel.update(s);
    const retry = bleSec(m).querySelector('[data-action="ble-retry"]');
    const scan = bleSec(m).querySelector('[data-action="ble-scan"]');
    const note = bleSec(m).querySelector('[data-role="ble-incoming"]');
    const settle = () => new Promise(resolve => setImmediate(resolve));
    assert.equal(retry.hidden, false);
    t.after(() => { if (ending !== "stopped") m.panel.unmount(); });
    t.mock.timers.enable({ apis: ["setTimeout"] });
    retry.click();
    retry.click();
    await settle();
    assert.equal(cmds(m, "set_listening").length, 0);
    assert.deepEqual(cmds(m, "retry_listening").map(c => c.args), [{ target: "bluetooth" }]);
    assert.equal(retry.getAttribute("aria-disabled"), "true");
    assert.match(note.textContent, /Retrying/);
    if (ending === "active") {
      let focused = 0;
      m.root.ownerDocument.activeElement = retry;
      scan.focus = () => focused++;
      s.backends.radio.advertising = "active";
      m.panel.update(s);
      assert.equal(focused, 1);
      assert.ok(retry.hidden);
      assert.match(note.textContent, /can find/);
    } else if (ending === "off") {
      s.settings.listening = false;
      m.panel.update(s);
      assert.ok(retry.hidden);
    } else if (ending === "stopped") {
      m.panel.unmount();
    } else if (ending === "timeout") {
      t.mock.timers.tick(5100);
      await settle();
      assert.match(note.textContent, /Could not confirm/);
      assert.notEqual(retry.getAttribute("aria-disabled"), "true");
    }
    release({ code: "settings_conflict", message: "Old failure" });
    await settle();
    if (ending === "failed") assert.match(note.textContent, /changed|Settings/);
    else assert.doesNotMatch(note.textContent, /Old failure/);
    assert.equal(cmds(m, "retry_listening").length, 1);
    assert.equal(cmds(m, "set_listening").length, 0);
  });
}
