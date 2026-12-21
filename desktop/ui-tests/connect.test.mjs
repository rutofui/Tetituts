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
  assert.deepEqual(cmds(m, "diagnose"), [{ cmd: "diagnose", args: { endpoint: "mac.local:24832" } }]);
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
  await diagStart(m);
  const failure = m.raw.events.diagnosis_failed;
  for (const step of [
    failure,
    { ...failure, code: "future_code", message: "Gagal. Coba lagi.", advice: "Periksa koneksi. Buka jaringan." },
  ]) {
    m.ipc.emit(m.ipc.EVENTS.diagnosis, { type: "diagnosis", endpoint: "192.168.1.20:24832", steps: [step] });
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
  m.ipc.emit(m.ipc.EVENTS.diagnosis, {
    type: "diagnosis", endpoint: "192.168.1.20:24832", steps: [{ name, status, detail, elapsed_ms }],
  });
  assert.equal(txt(role(m, "message")), detail);
  assert.equal(txt(role(m, "verdict-advice")), detail);
  assert.equal(role(m, "advice"), null);
});

test("diagnosis: langkah ok/skipped/nama tak dikenal tampil; event endpoint lain diabaikan", async () => {
  const m = await mountWith({ diagnose: () => ({}) }); // diagnose berhasil dimulai; hasil lewat event
  // sebelum ada permintaan: diabaikan
  m.ipc.emit(m.ipc.EVENTS.diagnosis, m.raw.events.event_diagnosis);
  assert.equal(m.root.querySelector('[data-role="diagnosis"]').hidden, true);
  const man = sec(m, "manual");
  man.querySelector('[data-field="host"]').value = "192.168.1.20";
  man.querySelector('[data-action="check"]').click();
  await tick();
  m.ipc.emit(m.ipc.EVENTS.diagnosis, { type: "diagnosis", endpoint: "10.9.9.9:1", steps: [{ name: "tcp", status: "ok", detail: "asing", elapsed_ms: 1 }] });
  assert.equal(m.root.querySelector('[data-step="tcp"]'), null);
  m.ipc.emit(m.ipc.EVENTS.diagnosis, m.raw.events.event_diagnosis); // fixture: tcp ok, tls failed, trust skipped
  assert.match(txt(role(m, "verdict")), /responded.*secure connection failed/);
  assert.equal(m.root.querySelector('[data-step="tcp"]').getAttribute("data-status"), "ok");
  assert.equal(txt(m.root.querySelector('[data-step="tcp"]').querySelector('[data-role="detail"]')).trim(), "connected");
  const tls = m.root.querySelector('[data-step="tls"]');
  assert.equal(txt(tls.querySelector('[data-role="message"]')), "unknown certificate");
  assert.equal(tls.querySelector('[data-role="advice"]'), null); // fixture lama tanpa saran terpisah
  assert.equal(m.root.querySelector('[data-step="trust"]').getAttribute("data-status"), "skipped");
  // nama langkah tak dikenal tetap tampil
  m.ipc.emit(m.ipc.EVENTS.diagnosis, { type: "diagnosis", endpoint: "192.168.1.20:24832", steps: [{ name: "baru", status: "ok", detail: "", elapsed_ms: 0 }] });
  assert.equal(txt(m.root.querySelector('[data-step="baru"]').querySelector('[data-role="label"]')), "baru");
  assert.equal(m.root.querySelector('[data-step="tcp"]'), null); // diganti hasil terbaru
});

// ---- label status ----
test("label status rute mengikuti fixture dan support buatan", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  m.panel.update(m.raw.state);
  const lbl = (n) => txt(sec(m, n).querySelector('[data-role="support"]'));
  assert.equal(lbl("lan"), "Experimental"); // macos/lan menunggu-gerbang
  assert.equal(lbl("manual"), "Experimental");
  assert.equal(lbl("tailscale"), "Experimental"); // tanpa sel
  const shared = m.root.querySelector('[data-role="common-support"]');
  assert.ok(!shared.hidden && txt(shared) === "Experimental");
  assert.equal(shared.getAttribute("tabindex"), "0");
  assert.ok(shared.getAttribute("data-tooltip").includes(LABEL_UNVERIFIED));
  assert.ok(shared.getAttribute("aria-label").includes(LABEL_UNVERIFIED));
  assert.equal(sec(m, "lan").querySelector('[data-role="support"]').hidden, true);
  const s = structuredClone(m.raw.state);
  const cell = (route, status) => ({ os: "macos", role: "controller", feature: "capture", route, status });
  s.support = [cell("lan", "adapter-compiled"), cell("tailscale", "not-implemented"), cell("ble", "passed")];
  m.panel.update(s);
  assert.equal(lbl("lan"), LABEL_NOT_BUILT);
  assert.equal(lbl("manual"), LABEL_NOT_BUILT);
  assert.equal(lbl("tailscale"), LABEL_NOT_DONE);
  assert.equal(shared.hidden, true);
  assert.equal(shared.hasAttribute("tabindex"), false);
  assert.equal(sec(m, "lan").querySelector('[data-role="support"]').hidden, false);
  assert.equal(sec(m, "ble").querySelector('[data-role="support"]').hidden, true); // lulus: tanpa label
  s.support.push({ ...cell("lan", "not-implemented"), feature: "inject" });
  m.panel.update(s);
  assert.equal(lbl("lan"), LABEL_NOT_DONE); // terburuk
  // OS lain tidak ikut
  const w = await mountPanel("connect", { ctx: { os: "windows" } });
  w.panel.update(s);
  assert.equal(txt(sec(w, "lan").querySelector('[data-role="support"]')), "Experimental");
});

// sel nyata support-matrix.json dalam bentuk IPC. Pemetaan = cmd_state::ipc_status
// (dikunci tes Rust `ipc_status_keeps_not_built_and_gate_wins`).
test("desktop builds cover IP and Bluetooth on Windows, macOS, X11 and Wayland pending hardware checks", async () => {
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
    for (const route of ["lan", "tailscale", "ble"]) {
      assert.equal(txt(sec(m, route).querySelector('[data-role="support"]')), "Experimental", session);
    }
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
  m.ipc.emit(m.ipc.EVENTS.diagnosis, m.raw.events.event_diagnosis);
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
  assert.ok(empty.hidden);
  assert.equal(retry.hidden, false);
  retry.click();
  await tick();
  assert.equal(empty.hidden, false);
  assert.match(txt(empty), /same Wi-Fi or wired network/);
  assert.match(txt(empty), /On the target computer, open Tetituts/);
  m.panel.update(m.s);
  assert.ok(empty.hidden);
  m.panel.unmount();
});

test("Perangkat dan Koneksi berbagi galat penemuan, percobaan ulang, dan alamat LAN yang dapat disalin", async () => {
  const m = await setupFake();
  let attempts = 0;
  m.ipc.useFake({ ...m.fake, handlers: { lan_browse: ({ on }) => {
    if (on && ++attempts === 1) throw new Error("Jaringan tidak tersedia");
  } } });
  const doc = createDocument(["devices", "connect"]);
  const copied = [];
  doc.defaultView = { navigator: { clipboard: { writeText: async value => copied.push(value) } } };
  const ctx = { ipc: m.ipc, state: m.state, os: "macos" };
  const deviceRoot = doc.querySelector('[data-panel="devices"]');
  const connectRoot = doc.querySelector('[data-panel="connect"]');
  const devices = (await import("../ui/panels/devices.js")).mount(deviceRoot, ctx);
  const connection = connect.mount(connectRoot, ctx);
  try {
    const s = structuredClone(m.raw.state);
    s.candidates = [];
    s.me.port = 24999;
    s.me.addresses = ["192.0.2.47", "[2001:db8::1]:24999"];
    devices.update(s);
    connection.update(s);
    await tick();
    assert.match(deviceRoot.querySelector('[role="alert"]').textContent, /Jaringan tidak tersedia/);
    deviceRoot.querySelector('[data-action="lan-retry"]').click();
    await tick();
    assert.equal(attempts, 2);
    assert.ok(!deviceRoot.querySelector('[data-action="lan-retry"]'));
    assert.ok(connectRoot.querySelector('[data-action="lan-retry"]').hidden);
    for (const panel of [deviceRoot, connectRoot]) {
      panel.querySelector('[aria-label="Copy address 192.0.2.47:24999"]').click();
      panel.querySelector('[aria-label="Copy address [2001:db8::1]:24999"]').click();
    }
    await tick();
    assert.deepEqual(copied, ["192.0.2.47:24999", "[2001:db8::1]:24999", "192.0.2.47:24999", "[2001:db8::1]:24999"]);
    devices.update({ ...s, me: { ...s.me, listening: false } });
    assert.ok(!deviceRoot.querySelector('[aria-label="This computer’s LAN address"]'));
  } finally { devices.unmount(); connection.unmount(); }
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
  s.me.tailscale = { state: "stopped", addresses: [], detail: "Belum login ke tailnet" };
  m.panel.update(s);
  assert.equal(txt(ts.querySelector('[data-role="ts-detail"]')), "Belum login ke tailnet");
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
  assert.deepEqual(cmds(m, "diagnose"), [{ cmd: "diagnose", args: { endpoint: "100.64.0.9:24832" } }]);
  // hasil diagnosis lewat event
  m.ipc.emit(m.ipc.EVENTS.diagnosis, { type: "diagnosis", endpoint: "100.64.0.9:24832", steps: [{ name: "tcp", status: "ok", detail: "connected", elapsed_ms: 4 }] });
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

test("ctx.os kosong: label belum terverifikasi, tidak melempar", async () => {
  const m = await mountPanel("connect", { ctx: { os: undefined } });
  m.panel.update(m.raw.state);
  assert.ok(txt(sec(m, "lan").querySelector('[data-role="support"]')));
});

// ---- W-4: celah mutan ----
test("manual: port kustom host:port sampai ke diagnose dan pair_with", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  const man = sec(m, "manual");
  man.querySelector('[data-field="host"]').value = "10.0.0.2:30000";
  man.querySelector('[data-action="check"]').click();
  await tick();
  assert.deepEqual(cmds(m, "diagnose"), [{ cmd: "diagnose", args: { endpoint: "10.0.0.2:30000" } }]);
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
  m.ipc.emit(m.ipc.EVENTS.diagnosis, { type: "diagnosis", endpoint: "10.0.0.2:24832", steps: [{ name: "tcp", status: "ok", detail: "", elapsed_ms: 1 }] });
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

test("Bluetooth handles a pending restart, independent roles, retries and stale scan errors", async () => {
  const m = await mountVis({ set_listening: () => ({}) });
  const { s } = m;
  const scan = bleSec(m).querySelector('[data-action="ble-scan"]');
  const retry = bleSec(m).querySelector('[data-action="ble-retry"]');
  const incoming = bleSec(m).querySelector('[data-role="ble-incoming"]');
  const error = bleSec(m).querySelector('[data-role="ble-error"]');
  s.support = [{ os: "windows", route: "ble", status: "pending-validation" }];
  s.me.listening = s.settings.listening = true;
  s.backends = { session: "windows", ble: false, radio: null };
  m.panel.update(s);
  assert.match(txt(incoming), /Restart/);
  assert.ok(scan.disabled);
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
  assert.deepEqual(cmds(m, "set_listening").map(c => c.args), [{ on: true }]);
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

test("BLE: tersembunyi saat experimental.ble mati, terlihat dan berlabel Eksperimental saat hidup", async () => {
  const off = await mountVis({}, { ble: false });
  assert.equal(bleSec(off).hidden, true);
  const on = await mountVis();
  assert.equal(bleSec(on).hidden, false);
  assert.match(txt(bleSec(on).querySelector('[data-role="experimental"]')), /experimental/i);
  assert.equal(bleSec(on).querySelector('[data-role="ble-status"]').getAttribute("aria-live"), "polite");
});

test("BLE: pindai memanggil ble_browse on lalu off; tombol dan status mengikuti", async () => {
  const m = await mountVis();
  const btn = bleSec(m).querySelector('[data-action="ble-scan"]');
  assert.equal(txt(btn), "Find devices");
  btn.click();
  await tick();
  assert.deepEqual(bleOnOff(m), [true]);
  assert.equal(txt(btn), "Stop searching");
  assert.match(txt(bleSec(m).querySelector('[data-role="ble-status"]')), /Searching/);
  btn.click();
  await tick();
  assert.deepEqual(bleOnOff(m), [true, false]);
  assert.equal(txt(btn), "Find devices");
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

const BLE_OFF_TEXT = "Bluetooth is unavailable. Turn it on in Settings, then restart Tetituts.";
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
  assert.equal(txt(btn), "Find devices");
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
  assert.equal(txt(bleSec(m).querySelector('[data-action="ble-scan"]')), "Find devices");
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

test("urutan: langkah, lalu LAN -> terpasang -> diagnosis -> manual; kanan: komputer ini lebih dulu", async () => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  assert.equal(role(m, "steps").children.length, 3);
  const [left, right] = m.root.children.at(-1).children;
  const names = (col) => col.children.map((c) => c.getAttribute("data-section") ?? c.getAttribute("data-role"));
  assert.deepEqual(names(left), ["lan", "paired", "diagnosis", "manual"]);
  assert.deepEqual(names(right), ["me", "tailscale", "ble"]);
  assert.equal(sec(m, "me").querySelector('[data-role="support"]'), null);
  m.panel.update(m.raw.state);
  assert.ok(sec(m, "me").querySelector('[aria-label="This computer’s LAN address"]'));
});

test("LAN kosong: Enter address instead membuka formulir manual dan memfokus kolom alamat", async () => {
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); };
  try {
    const m = await mountVis();
    m.panel.update({ ...m.s, candidates: [] });
    const box = sec(m, "manual").querySelector("details");
    assert.equal(box.hasAttribute("open"), false);
    assert.match(txt(sec(m, "lan").querySelector('[data-role="lan-empty"]')), /^Searching for computers on this network…/);
    sec(m, "lan").querySelector('[data-action="show-manual"]').click();
    assert.equal(box.hasAttribute("open"), true);
    assert.ok(focused.at(-1) === sec(m, "manual").querySelector('[data-field="host"]'));
    m.panel.update(m.s);
    assert.equal(sec(m, "lan").querySelector('[data-action="show-manual"]').hidden, true);
    m.panel.unmount();
  } finally {
    delete Element.prototype.focus;
  }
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
    m.ipc.emit(m.ipc.EVENTS.diagnosis, { endpoint: "office.local:24832", steps });
    assert.doesNotMatch(txt(role(m, "verdict")), /reachable|can pair/);
  }
  m.ipc.emit(m.ipc.EVENTS.diagnosis, { endpoint: "office.local:24832", steps: [{ name: "tls", status: "ok" }] });
  t.mock.timers.tick(30000);
  assert.match(txt(role(m, "verdict")), /reachable/);
});

test("a diagnosis event wins over a delayed command error", async t => {
  let reject;
  const m = await mountWith({ diagnose: () => new Promise((_, fail) => { reject = fail; }) });
  t.after(() => m.panel.unmount());
  await diagStart(m);
  m.ipc.emit(m.ipc.EVENTS.diagnosis, m.raw.events.event_diagnosis);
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
  m.ipc.emit(m.ipc.EVENTS.diagnosis, { type: "diagnosis", endpoint: ep, steps: [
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
  m.ipc.emit(m.ipc.EVENTS.diagnosis, { type: "diagnosis", endpoint: ep, steps: [
    { name: "tcp", status: "ok", detail: "connected", elapsed_ms: 1 },
    { name: "tls", status: "ok", detail: "", elapsed_ms: 1 },
  ] });
  assert.equal(txt(role(m, "verdict")), `${ep} is reachable. You can pair.`);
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
  assert.deepEqual(cmds(m, "diagnose"), [{ cmd: "diagnose", args: { endpoint: "100.64.0.9:24832" } }]);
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

test("Devices and Network share one pairing window request until the engine confirms it", async t => {
  const env = await setupFake();
  let failClose;
  env.ipc.useFake({ ...env.fake, handlers: { ...env.fake.handlers, pairing_open() {},
    pairing_close: () => new Promise((_, fail) => { failClose = fail; }) } });
  const doc = createDocument(["devices", "connect"]);
  const ctx = { ipc: env.ipc, state: env.state, os: "windows" };
  const devices = (await import("../ui/panels/devices.js")).mount(doc.querySelector('[data-panel="devices"]'), ctx);
  const network = connect.mount(doc.querySelector('[data-panel="connect"]'), ctx);
  t.after(() => { devices.unmount(); network.unmount(); });
  const update = open_until => {
    const s = { ...env.raw.state, pairing: { open_until, attempts_left: 2 } };
    devices.update(s);
    network.update(s);
  };
  const buttons = action => doc.querySelectorAll(`[data-action="pairing-${action}"]`).filter(b => !b.hidden);
  update(null);
  buttons("open")[0].click();
  await tick();
  update(null);
  assert.equal(buttons("open").length, 2);
  assert.ok(buttons("open").every(b => b.getAttribute("aria-disabled") === "true"));
  buttons("open")[1].click();
  assert.equal(cmds(env, "pairing_open").length, 1);
  update(Date.now() + 60000);
  assert.ok(buttons("close").every(b => !b.hasAttribute("aria-disabled")));
  for (const b of buttons("close")) b.click();
  assert.equal(cmds(env, "pairing_close").length, 1);
  update(null);
  failClose(new Error("Old close failure"));
  await tick();
  assert.ok(buttons("open").every(b => !b.hasAttribute("aria-disabled")));
  assert.equal(doc.querySelector('[role="status"]').textContent, "");
});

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
  assert.match(notices[0], /not confirmed/);
  assert.ok(!allow.hasAttribute("aria-disabled"));
  allow.click();
  assert.equal(cmds(m, "pairing_open").length, 2);
});

test("komputer ini: Allow pairing memanggil pairing_open; tidak ada invoke tambahan saat dipasang", async () => {
  const shown = [];
  const m = await mountWith({ lan_browse: () => ({}), pairing_open: () => ({}), pairing_close: () => ({}) }, { os: "macos", show: (p) => shown.push(p) });
  await tick();
  assert.deepEqual(m.ipc.calls(), [{ cmd: "lan_browse", args: { on: true } }]);
  const s = structuredClone(m.raw.state);
  s.pairing = { open_until: null, attempts_left: 0, closed_reason: null };
  m.panel.update(s);
  const me = sec(m, "me");
  const allow = me.querySelector('[data-action="pairing-open"]');
  const stop = me.querySelector('[data-action="pairing-close"]');
  assert.equal(txt(me.querySelector('[data-role="me-name"]')), s.me.name);
  assert.equal(me.querySelector('[data-role="pairing-hint"]').hidden, false);
  assert.equal(me.querySelector('[data-role="pairing-open"]').hidden, true);
  assert.ok(!allow.hidden && stop.hidden && !allow.hasAttribute("disabled"));
  allow.click();
  await tick();
  assert.deepEqual(cmds(m, "pairing_open"), [{ cmd: "pairing_open", args: undefined }]);
  // jendela terbuka
  s.pairing.open_until = Date.now() + 60_000;
  m.panel.update(structuredClone(s));
  assert.equal(txt(me.querySelector('[data-role="pairing-open"]')), `Ready to pair. On the other computer, select Pair next to ${s.me.name}.`);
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
  assert.equal(txt(me.querySelector('[data-role="listening-off"]')), "Incoming connections are off.");
  assert.equal(me.querySelector('[data-role="listening-off"]').hidden, false);
  assert.ok(allow.hasAttribute("disabled"));
  me.querySelector('[data-action="settings"]').click();
  assert.deepEqual(shown, ["settings"]);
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
  m.ipc.emit(m.ipc.EVENTS.diagnosis, failure);
  assert.equal(role(m, "verdict").getAttribute("data-state"), "failed");
  pair.click();
  await tick();
  m.ipc.emit(m.ipc.EVENTS.pairing, { type: "pairing_result", attempt, ok: true });
  m.ipc.emit(m.ipc.EVENTS.diagnosis, failure);
  assert.equal(role(m, "diagnosis").hidden, true);
  assert.equal(txt(role(m, "status")), "Paired.");
});

test("pairing_result: sukses, jendela target tertutup, dan gagal lain memicu diagnosis", async () => {
  let attempt = 10;
  const m = await mountWith({ diagnose: () => ({}), pair_with: () => ({ attempt: ++attempt }) });
  const man = sec(m, "manual");
  const result = (extra) => m.ipc.emit(m.ipc.EVENTS.pairing, { type: "pairing_result", attempt, ok: false, peer: null, why: "failed", ...extra });
  const pairNow = async () => { man.querySelector('[data-action="pair"]').click(); await tick(); };
  man.querySelector('[data-field="host"]').value = "10.0.0.2";

  await pairNow();
  assert.match(txt(role(m, "status")), /^Pairing request sent\. If no code appears, select Allow pairing on the other computer/);
  result({ attempt: 999 }); // percobaan lain (mis. dari panel Devices): diabaikan
  assert.equal(role(m, "error").hidden, true);
  result({ why: "target_window_closed" });
  assert.equal(txt(role(m, "error")), "Select Allow pairing on the other computer, then select Pair again.");
  assert.equal(role(m, "status").hidden, true);
  assert.equal(cmds(m, "diagnose").length, 0);

  await pairNow();
  result({ why: "expired" });
  assert.match(txt(role(m, "error")), /pairing code expired.*Allow pairing.*new code/);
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
  assert.deepEqual(cmds(m, "diagnose"), [{ cmd: "diagnose", args: { endpoint: "10.0.0.2:24832" } }]);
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

test("Editing an address clears the verdict and ignores delayed results for the old address", async t => {
  let rejectFirst;
  const m = await mountWith({ diagnose: ({ endpoint }) => endpoint.startsWith("192.")
    ? new Promise((_, reject) => { rejectFirst = reject; }) : {} });
  t.after(() => m.panel.unmount());
  const result = endpoint => m.ipc.emit(m.ipc.EVENTS.diagnosis, {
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

test("Pairing is guarded until the matching result across manual input, rediscovery and Devices", async t => {
  const m = await mountPanel("connect", { ctx: { os: "macos" } });
  const devices = await import("../ui/panels/devices.js");
  const root = m.doc.createElement("section");
  const panel = devices.mount(root, m.ctx);
  t.after(() => { panel.unmount(); m.panel.unmount(); });
  const state = structuredClone(m.raw.state);
  m.panel.update(state);
  panel.update(state);
  const host = sec(m, "manual").querySelector('[data-field="host"]');
  host.value = "10.0.0.2";
  for (const event of [{ isComposing: true }, { repeat: true }, { keyCode: 229 }]) {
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
  panel.update(state);
  for (const target of [m.root, root]) {
    const pairs = target.querySelectorAll('[data-action="pair"]');
    assert.ok(pairs.length);
    for (const b of pairs) {
      assert.equal(b.getAttribute("aria-disabled"), "true");
      b.click();
    }
  }
  await tick();
  assert.equal(cmds(m, "pair_with").length, 1);
  assert.ok(role(m, "error").hidden);
  completePair(m);
  assert.equal(txt(role(m, "status")), "Paired.");
  assert.ok(role(m, "error").hidden);
  const candidate = root.querySelector('[data-action="pair"]');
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
  assert.match(txt(role(m, "error")), /^Select Allow pairing on the other computer/);
  assert.equal(role(m, "status").hidden, true);
});

test("pair_with menolak alamat_manual_penuh dari baris LAN -> LIMIT_MESSAGE", async () => {
  const m = await mountWith({ pair_with: () => { throw { code: "alamat_manual_penuh", message: "mentah" }; } });
  m.panel.update(m.raw.state);
  sec(m, "lan").querySelector('[data-action="pair"]').click();
  await tick();
  assert.equal(txt(role(m, "error")), LIMIT_MESSAGE);
});
