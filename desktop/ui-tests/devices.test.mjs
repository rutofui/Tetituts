import test, { mock } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { UI_DIR, Element, readRawFixtures, mountPanel } from "./harness.mjs";

const P2 = "2222222222222222222222222222222222222222222222222222222222222222";
const P3 = "3333333333333333333333333333333333333333333333333333333333333333";
const PAIRING = "tetituts://pairing";
const q = (m, sel) => {
  let n = m.root;
  for (const part of sel.split(/(?<=\]) (?=[\[a-z])/)) { n = n?.querySelector(part) ?? null; }
  return n;
};
const qa = (m, sel) => m.root.querySelectorAll(sel);
const tick = () => new Promise((r) => setImmediate(r));
const cmds = (m, c) => m.ipc.calls().filter((x) => x.cmd === c);
const base = () => structuredClone(readRawFixtures().state);
// The complete fixture exercises both incoming control and a stale broadcast.
// Start ordinary manual control tests from a single, local session.
const localState = () => ({ ...base(), controlled_by: null, focus: { mode: "local" } });
const controlReadyState = () => {
  const s = localState();
  s.os_permissions.accessibility = "granted";
  s.os_permissions.listen_events = "granted";
  return s;
};

const NOOPS = Object.fromEntries(["peer_connect", "peer_disconnect", "peer_forget", "focus_set", "peer_set_perms", "peer_set_options", "pairing_open", "pairing_close", "pairing_confirm", "pair_with"].map((c) => [c, () => undefined]));

// useFake mengosongkan pendengar, jadi pasang handler lalu pasang ulang panel.
async function remount(m, state, handlers) {
  m.panel.unmount();
  m.ipc.useFake({ state: structuredClone(state), handlers });
  const mod = await import(pathToFileURL(path.join(UI_DIR, "panels", "devices.js")).href);
  m.panel = mod.mount(m.root, m.ctx);
  m.panel.update(structuredClone(state));
}
async function open(state = base(), ctx) {
  const m = await mountPanel("devices", { ctx });
  await remount(m, state, NOOPS);
  return m;
}
const prompt = (o = {}) => ({ type: "pairing_prompt", attempt: 3, name: "Office PC", code: "482913", fingerprint: "ab12 cd34 ef56 7890 ab12 cd34 ef56 7890", initiator: false, ...o });
const flags = (m, attr) => Object.fromEntries(qa(m, `[${attr}]`).map((e) => [e.getAttribute(attr), e.checked]));

test("Devices distinguishes direct, relayed, unknown and offline routes and updates latency", async () => {
  const s = localState();
  const m = await open(s);
  const p = s.peers.find(peer => peer.id === P3);
  const label = () => q(m, `[data-peer="${P3}"] [data-field="route"]`)?.textContent;
  assert.match(label(), /Direct on local network/);
  for (const [route, expected] of [
    [{kind: "tailscale", class: "slow", direct: false, rtt_ms: 130}, /Relayed via Tailscale · slow route · round trip ≤ 130 ms/],
    [{kind: "tailscale", class: "slow"}, /^Tailscale · slow route$/],
    [{kind: "tailscale", class: "slow", direct: true}, /^Direct via Tailscale/],
    [{kind: "ble", class: "slow"}, /Bluetooth · slow route/],
  ]) {
    p.route = route;
    m.panel.update(structuredClone(s));
    assert.match(label(), expected);
  }
  p.online = false;
  m.panel.update(s);
  assert.equal(label(), undefined);
});

test("a latency sample updates the label in place without replacing focused permission controls", async t => {
  const s = localState(), p = s.peers[0];
  const m = await open(s);
  t.after(() => m.panel.unmount());
  const row = () => q(m, `[data-peer="${p.id}"]`);
  const input = row().querySelector("[data-perm]");
  assert.ok(input);
  m.doc.activeElement = input;
  for (const latency of [12, 15, 0]) {
    p.route.rtt_ms = latency;
    m.panel.update(structuredClone(s));
    assert.ok(input === row().querySelector("[data-perm]"));
    assert.ok(input === m.doc.activeElement);
    const text = row().querySelector('[data-field="route"]').textContent;
    if (latency) assert.ok(text.endsWith(`${latency} ms`));
    else assert.doesNotMatch(text, /round trip/);
  }
});

test("slow route notice waits for idle, survives snapshots and cools down across reconnects", async () => {
  const { slowRouteNotice } = await import(pathToFileURL(path.join(UI_DIR, "panels/devices/route.js")).href);
  const messages = [];
  let now = 0, busy = true;
  const check = slowRouteNotice((message, opts) => {
    assert.equal(opts.ifIdle, true);
    return busy ? 0 : messages.push(message);
  }, () => now);
  const peer = { online: true, id: P3, name: "private", addresses: ["private"], route: {class: "slow"} };
  check([peer]);
  assert.equal(messages.length, 0);
  busy = false;
  check([peer]);
  check([peer]);
  check([]);
  check([peer]);
  now += 600001;
  check([peer]);
  assert.equal(messages.length, 1);
  assert.match(messages[0], /pointer may lag.*same local network.*direct/);
  assert.doesNotMatch(messages[0], /private/);
  check([]);
  check([peer]);
  assert.equal(messages.length, 2);
});

test("peer dan kandidat fixture dirender", async () => {
  const m = await open();
  const p3 = q(m, `[data-peer="${P3}"]`), p2 = q(m, `[data-peer="${P2}"]`);
  assert.equal(p3.querySelector('[data-field="name"]').textContent, "Office PC");
  assert.equal(p3.querySelector('[data-field="status"]').textContent, "Connected");
  assert.equal(p3.querySelector('[data-field="platform"]').textContent, "Windows");
  assert.equal(p3.querySelector("[data-os]").getAttribute("data-os"), "windows");
  assert.equal(p2.querySelector("[data-os]").getAttribute("data-os"), "unknown");
  assert.ok(!p2.querySelector('[data-field="platform"]'));
  assert.match(p3.querySelector('[data-field="route"]').textContent, /LAN.*fast/);
  assert.equal(p2.querySelector('[data-field="status"]').textContent, "Disconnected");
  assert.match(p2.querySelector('[data-field="last_error"]').textContent, /connection refused/);
  assert.match(p3.querySelector('[data-field="caps"]').textContent, /Receives remote input/);
  assert.ok(!p3.querySelector('[data-field="focus"]'), "incoming session has priority over stale broadcast");
  assert.ok(!p3.querySelector('[data-action="focus"]'));
  assert.ok(!p2.querySelector('[data-field="controlling"]'), "an offline peer cannot advertise active control");
  const active = base();
  active.peers[1].online = true;
  m.panel.update(active);
  assert.match(q(m, `[data-peer="${P2}"] [data-field="controlling"]`).textContent, /Controlling this computer/);
  assert.equal(qa(m, "[data-candidate]").length, 2);
  assert.equal(q(m, '[data-candidate="0"] [data-field="name"]').textContent, "Linux Laptop");
  assert.ok(q(m, '[data-candidate="0"] [data-field="paired"]') === null, "kandidat 0 tanpa lencana");
  assert.equal(q(m, '[data-candidate="1"] [data-field="paired"]').textContent, "Already paired");
});

test("pending_pair tampil", async () => {
  const s = base(); s.peers[0].pending_pair = true;
  const m = await open(s);
  const row = q(m, `[data-peer="${P3}"]`);
  assert.deepEqual(row.querySelectorAll('[data-field="status"]').map(n => n.textContent), ["Waiting for pairing confirmation"]);
  assert.ok(!row.querySelector('[data-action="focus"]'));
});

test("pintasan kembali yang terpasang tampil sebelum dan selama kendali", async () => {
  const s = localState();
  s.settings.chord = { ctrl: false, alt: true, shift: false, meta: true, key: "KeyQ" };
  s.peers[0].their_perms = { ...s.peers[0].their_perms, control: true };
  const m = await open(s, { os: "macos" });
  const peers = q(m, '[data-section="peers"]');
  assert.ok(!peers.querySelector('[id="dev-return-shortcut"]'));
  assert.ok(q(m, `[data-peer="${P3}"] [data-action="focus"]`).disabled);
  assert.match(q(m, `[data-peer="${P3}"] [data-field="control-why"]`).textContent, /Accessibility/);
  s.os_permissions.accessibility = "granted";
  m.panel.update(s);
  assert.match(peers.querySelector('[id="dev-return-shortcut"]').textContent, /Option \+ Cmd \+ Q/);
  assert.equal(q(m, `[data-peer="${P3}"] [data-action="focus"]`).getAttribute("aria-describedby"), "dev-return-shortcut");
  m.panel.update({ ...s, focus: { mode: "remote", peer: P3 } });
  assert.ok(!q(m, '[id="dev-return-shortcut"]'), "the session bar now owns the shortcut");
  assert.ok(!q(m, '[data-action="focus-local"]'));
  assert.ok(!q(m, '[data-action="focus"]'));
  m.panel.unmount();
});

test("state null/kosong aman dan update berulang tidak menggandakan", async () => {
  const m = await open();
  m.panel.update(null);
  assert.equal(qa(m, "[data-peer]").length, 0);
  const s = base(); s.peers = []; s.candidates = [];
  m.panel.update(s);
  assert.equal(qa(m, "[data-candidate]").length, 0);
  for (let i = 0; i < 3; i++) m.panel.update(base());
  assert.equal(qa(m, "[data-peer]").length, 2);
  assert.equal(qa(m, "[data-candidate]").length, 2);
  assert.equal(qa(m, '[data-action="pairing-open"]').length, 1);
  m.panel.unmount();
});

test("first discovery offers a manual address without requiring a trip to Settings", async () => {
  const targets = [];
  const s = base(); s.peers = []; s.candidates = []; s.me.controller = false;
  const m = await open(s, { show: (name) => targets.push(name) });
  q(m, '[data-action="connect-address"]').click();
  assert.ok(q(m, '[data-hint="controller"]').closest("[hidden]"));
  assert.deepEqual(targets, ["connect"]);
});

test("pairing sukses: Cocok -> pairing_confirm K-5 -> result menutup dialog", async () => {
  const m = await open();
  m.ipc.emit(PAIRING, prompt());
  const dlg = q(m, '[role="dialog"]');
  assert.equal(dlg.getAttribute("aria-modal"), "true");
  assert.equal(q(m, '[data-slot="dialog"]').querySelectorAll('[class="dev-backdrop"]').length, 1); // n-N4: latar pemblokir klik
  assert.ok(dlg.getAttribute("aria-labelledby"));
  assert.equal(q(m, '[data-field="code"]').textContent, "482913");
  assert.match(q(m, '[data-field="name_note"]').textContent, /unverified/);
  assert.equal(q(m, '[data-field="fingerprint"]').textContent, "ab12 cd34 ef56 7890 ab12 cd34 ef56 7890");
  assert.ok(q(m, "summary"));
  q(m, '[data-preset="control"]').click();
  q(m, '[data-action="pair-accept"]').click();
  await tick();
  assert.deepEqual(cmds(m, "pairing_confirm")[0].args, {
    attempt: 3, accept: true, make_controller: false,
    perms: { control: true, broadcast: false, clip_read: false, clip_write: false, files_send: false, files_receive: false },
  });
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 99, ok: true, peer: P3, why: null });
  assert.ok(q(m, '[role="dialog"]'));
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: true, peer: P3, why: null });
  assert.ok(q(m, '[role="dialog"]') === null, "dialog harus tertutup");
  assert.equal(qa(m, '[class="dev-backdrop"]').length, 0);
  assert.equal(q(m, '[role="status"]').textContent, "Pairing succeeded");
});

test("pairing gagal diterjemahkan", async () => {
  const m = await open();
  for (const [why, txt] of [["rejected", "rejected"], ["failed", "the session ended before pairing completed"],
    ["connection_timeout", "the connection timed out before a code appeared"],
    ["target_window_closed", "select “Allow pairing” on the target device, then try again"], ["aneh", "aneh"]]) {
    m.ipc.emit(PAIRING, prompt());
    m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: false, peer: null, why });
    assert.equal(q(m, '[role="status"]').textContent, `Pairing failed: ${txt}`);
  }
  m.ipc.emit(PAIRING, prompt());
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: false, peer: null, why: "expired" });
  assert.match(q(m, '[role="status"]').textContent, /pairing code expired.*Allow pairing.*new code/);
});

test("Tidak cocok: accept false, semua false; prompt baru menggantikan dan menolak attempt lama (n-N5)", async () => {
  const m = await open();
  const none = { control: false, broadcast: false, clip_read: false, clip_write: false, files_send: false, files_receive: false };
  m.ipc.emit(PAIRING, prompt({ attempt: 1, code: "111111" }));
  m.ipc.emit(PAIRING, prompt({ attempt: 2, code: "222222", initiator: true }));
  assert.equal(qa(m, '[role="dialog"]').length, 1);
  assert.equal(q(m, '[data-field="code"]').textContent, "222222");
  q(m, '[data-dperm="control"]').checked = true;
  q(m, '[data-dperm="control"]').dispatch("change");
  q(m, '[data-action="pair-reject"]').click();
  await tick();
  assert.deepEqual(cmds(m, "pairing_confirm").map((c) => c.args), [
    { attempt: 1, accept: false, make_controller: false, perms: none },
    { attempt: 2, accept: false, make_controller: false, perms: none },
  ]);
});

test("n-N5: prompt ulang attempt sama atau setelah Cocok tidak mengirim penolakan", async () => {
  const m = await open();
  await remount(m, base(), { pairing_confirm: () => new Promise(() => {}) });
  m.ipc.emit(PAIRING, prompt({ attempt: 1 }));
  m.ipc.emit(PAIRING, prompt({ attempt: 1 }));
  await tick();
  assert.equal(cmds(m, "pairing_confirm").length, 0);
  q(m, '[data-action="pair-accept"]').click();
  m.ipc.emit(PAIRING, prompt({ attempt: 2 }));
  await tick();
  assert.deepEqual(cmds(m, "pairing_confirm").map((c) => [c.args.attempt, c.args.accept]), [[1, true]]);
});

test("bawaan sakelar penjawab dan pemrakarsa; perubahan ikut terkirim", async () => {
  const m = await open();
  m.ipc.emit(PAIRING, prompt());
  assert.deepEqual(flags(m, "data-dperm"), { control: false, broadcast: false, clip_read: false, clip_write: false, files_send: false, files_receive: false });
  assert.ok(q(m, '[data-dperm="make_controller"]') === null, "penjawab tanpa make_controller");
  m.ipc.emit(PAIRING, prompt({ initiator: true }));
  assert.deepEqual(flags(m, "data-dperm"), { control: false, broadcast: false, clip_read: false, clip_write: false, files_send: false, files_receive: false, make_controller: false });
  const s = base(); s.me.controller = false;
  m.panel.update(s);
  m.ipc.emit(PAIRING, prompt({ initiator: true }));
  assert.equal(flags(m, "data-dperm").make_controller, false);
  q(m, '[data-preset="control"]').click();
  assert.equal(flags(m, "data-dperm").make_controller, true);
  const f = q(m, '[data-dperm="clip_read"]'); f.checked = true; f.dispatch("change");
  m.panel.update(s); // update tidak mengubah dialog
  q(m, '[data-action="pair-accept"]').click();
  await tick();
  const a = cmds(m, "pairing_confirm")[0].args;
  assert.equal(a.make_controller, true);
  assert.equal(a.perms.clip_read, true);
  assert.equal(a.perms.control, false);
});

test("make_controller false bila me.controller true", async () => {
  const m = await open();
  m.ipc.emit(PAIRING, prompt({ initiator: true }));
  q(m, '[data-action="pair-accept"]').click();
  await tick();
  assert.equal(cmds(m, "pairing_confirm")[0].args.make_controller, false);
});

test("jendela tertutup: alasan tampil", async () => {
  for (const [r, t] of [["expired", "Time expired"], ["attempts_exhausted", "No attempts left"], ["closed", "Closed"], ["paired", "Paired successfully"]]) {
    const s = base(); s.pairing = { open_until: null, attempts_left: 0, closed_reason: r };
    const m = await open(s);
    assert.equal(q(m, '[data-field="closed_reason"]').textContent, t);
    assert.ok(q(m, '[data-action="pairing-open"]'));
  }
});

test("panel dibiarkan terbuka tidak memanggil pairing_open; klik memanggil sekali", async () => {
  mock.timers.enable({ apis: ["Date", "setInterval"], now: 1795940000000 });
  try {
    const m = await open();
    m.panel.update(base());
    mock.timers.tick(130000);
    m.panel.update(base());
    assert.equal(cmds(m, "pairing_open").length, 0);
    const closed = base(); closed.pairing = { open_until: Date.now() - 1000, attempts_left: 0, closed_reason: "expired" };
    m.panel.update(closed);
    mock.timers.tick(130000);
    assert.equal(cmds(m, "pairing_open").length, 0);
    q(m, '[data-action="pairing-open"]').click();
    await tick();
    assert.equal(cmds(m, "pairing_open").length, 1);
    assert.equal(cmds(m, "pairing_open")[0].args, undefined);
    m.panel.unmount();
  } finally { mock.timers.reset(); }
});

test("hitung mundur, sisa percobaan, penutupan, tutup jendela", async () => {
  mock.timers.enable({ apis: ["Date", "setInterval"], now: 1795949950000 });
  try {
    const m = await open();
    assert.match(q(m, '[data-field="countdown"]').textContent, /50 s/);
    assert.match(q(m, '[data-field="attempts"]').textContent, /2/);
    mock.timers.tick(5000);
    assert.match(q(m, '[data-field="countdown"]').textContent, /45 s/);
    q(m, '[data-action="pairing-close"]').click();
    await tick();
    assert.equal(cmds(m, "pairing_close").length, 1);
    mock.timers.tick(50000);
    assert.ok(q(m, '[data-field="countdown"]') === null, "hitung mundur hilang");
    assert.ok(q(m, '[data-action="pairing-open"]'));
    m.panel.unmount();
  } finally { mock.timers.reset(); }
});

test("aksi peer memakai argumen K-5", async () => {
  const s = controlReadyState();
  s.peers[0].their_perms = { ...s.peers[0].their_perms, control: true }; // Kendalikan hanya aktif bila diizinkan
  const m = await open(s);
  const row = q(m, `[data-peer="${P3}"]`);
  const click = async (a) => { row.querySelector(`[data-action="${a}"]`).click(); await tick(); };
  q(m, `[data-peer="${P2}"] [data-action="connect"]`).click();
  await click("disconnect"); await click("focus");
  assert.deepEqual(cmds(m, "peer_connect")[0].args, { peer: P2 });
  assert.deepEqual(cmds(m, "peer_disconnect")[0].args, { peer: P3 });
  assert.deepEqual(cmds(m, "focus_set")[0].args, { target: { type: "peer", peer: P3 } });
  assert.ok(!q(m, '[data-action="focus-local"]'));
  // lupakan: dua langkah
  await click("forget");
  assert.equal(cmds(m, "peer_forget").length, 0);
  q(m, '[data-action="forget-cancel"]').click();
  assert.equal(cmds(m, "peer_forget").length, 0);
  await click("forget");
  q(m, '[data-action="forget-confirm"]').click(); await tick();
  assert.deepEqual(cmds(m, "peer_forget")[0].args, { peer: P3 });
  // izin: ubah satu, enam bool
  const cb = q(m, `[data-peer="${P3}"] [data-perm="control"]`);
  cb.checked = false; cb.dispatch("change"); await tick();
  assert.deepEqual(cmds(m, "peer_set_perms")[0].args, { peer: P3, perms: { control: false, broadcast: true, clip_read: true, clip_write: true, files_send: true, files_receive: true } });
  const sw = q(m, `[data-peer="${P3}"] [data-option="swap_ctrl_cmd"]`);
  sw.checked = false; sw.dispatch("change"); await tick();
  assert.deepEqual(cmds(m, "peer_set_options")[0].args, { peer: P3, auto_connect: true, swap_ctrl_cmd: false });
  const grants = q(m, `[data-peer="${P3}"] [data-field="their_perms"]`);
  assert.ok(grants.querySelectorAll("li").some(item => /read the clipboard/.test(item.textContent)));
});

test("Pairing waits for the matching result before admitting another candidate", async () => {
  const s = base();
  s.candidates.push({ name: "Kosong", addresses: [], source: "lan", paired_hint: false, ble_id: null });
  const m = await open(s);
  let attempt = 0;
  await remount(m, s, { pair_with: () => ({ attempt: ++attempt }) });
  q(m, '[data-candidate="0"] [data-action="pair"]').click();
  q(m, '[data-candidate="1"] [data-action="pair"]').click();
  await tick();
  assert.equal(cmds(m, "pair_with").length, 1);
  m.panel.update({ ...s, candidates: s.candidates.slice(0, 2) });
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 99, ok: false, why: "closed" });
  assert.match(q(m, '[role="status"]').textContent, /Pairing with/);
  assert.equal(q(m, '[data-candidate="1"] [data-action="pair"]').getAttribute("aria-disabled"), "true");
  q(m, '[data-candidate="1"] [data-action="pair"]').click();
  await tick();
  assert.equal(cmds(m, "pair_with").length, 1);
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 1, ok: false, why: "closed" });
  m.panel.update(s);
  assert.ok(!q(m, '[data-candidate="1"] [data-action="pair"]').hasAttribute("aria-disabled"));
  q(m, '[data-candidate="1"] [data-action="pair"]').click();
  await tick();
  assert.deepEqual(cmds(m, "pair_with").map((c) => c.args), [
    { endpoint: { type: "ip", value: "192.168.1.31:24832" } },
    { endpoint: { type: "ble", value: "AA:BB:CC:DD:EE:FF" } },
  ]);
  assert.equal(q(m, '[data-candidate="2"] [data-action="pair"]').getAttribute("disabled"), "");
});

test("bukan pengendali: petunjuk tampil dan reject bukan_pengendali", async () => {
  const s = base(); s.me.controller = false;
  const m = await open(s);
  assert.match(q(m, '[data-hint="controller"]').textContent, /Control other devices/);
  assert.ok(q(m, `[data-peer="${P2}"] [data-action="connect"]`));
  const m2 = await open();
  assert.equal(q(m2, '[data-hint="controller"]').textContent, "");
  await remount(m2, base(), { peer_connect: () => { throw { code: "bukan_pengendali", message: "x" }; } });
  q(m2, `[data-peer="${P2}"] [data-action="connect"]`).click();
  await tick();
  assert.match(q(m2, '[role="status"]').textContent, /Control other devices/);
  await remount(m2, base(), { peer_connect: () => { throw { code: "lain", message: "Gagal total" }; } });
  q(m2, `[data-peer="${P2}"] [data-action="connect"]`).click();
  await tick();
  assert.equal(q(m2, '[role="status"]').textContent, "Gagal total");
});

test("unmount menghentikan listen dan timer", async () => {
  mock.timers.enable({ apis: ["Date", "setInterval"], now: 1795949950000 });
  try {
    const m = await open();
    m.panel.unmount();
    m.ipc.emit(PAIRING, prompt());
    assert.ok(q(m, '[role="dialog"]') === null, "tanpa dialog setelah unmount");
    assert.equal(qa(m, "[data-peer]").length, 0);
    mock.timers.tick(10000);
    assert.ok(q(m, '[data-field="countdown"]') === null, "tanpa hitung mundur setelah unmount");
  } finally { mock.timers.reset(); }
});

test("aria: status polite; tanpa __TAURI__ di devices.js", async () => {
  const m = await open();
  const st = q(m, '[role="status"]');
  assert.equal(st.getAttribute("aria-live"), "polite");
  assert.ok(qa(m, "input").length > 0);
  const src = fs.readFileSync(path.join(UI_DIR, "panels", "devices.js"), "utf8");
  assert.ok(!src.includes("__TAURI__"));
});

test("kedaluwarsa dan percobaan habis: transisi dari jendela terbuka menampilkan alasan", async () => {
  mock.timers.enable({ apis: ["Date", "setInterval"], now: 1795949950000 });
  try {
    const m = await open();
    assert.ok(q(m, '[data-field="countdown"]'));
    const s = base(); s.pairing = { open_until: null, attempts_left: 0, closed_reason: "attempts_exhausted" };
    m.panel.update(s);
    assert.equal(q(m, '[data-field="closed_reason"]').textContent, "No attempts left");
    assert.ok(q(m, '[data-field="countdown"]') === null, "hitung mundur hilang");
    mock.timers.tick(5000);
    assert.equal(cmds(m, "pairing_open").length, 0);
    m.ipc.emit(PAIRING, prompt());
    m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: false, peer: null, why: "attempts_exhausted" });
    assert.equal(q(m, '[role="status"]').textContent, "Pairing failed: no attempts left");
    m.panel.unmount();
  } finally { mock.timers.reset(); }
});

test("fingerprint penuh ada di <details>; penjelasan pengendali hanya di pemrakarsa", async () => {
  const m = await open();
  m.ipc.emit(PAIRING, prompt({ initiator: true }));
  const det = q(m, '[data-field="fingerprint_box"]');
  assert.equal(det.querySelector('[data-field="fingerprint"]').textContent, "ab12 cd34 ef56 7890 ab12 cd34 ef56 7890");
  assert.ok(det.querySelector("summary"));
  assert.match(q(m, '[data-field="controller_note"]').textContent, /can read the data it forwards/);
  m.ipc.emit(PAIRING, prompt());
  assert.ok(q(m, '[data-field="controller_note"]') === null, "penjawab tanpa penjelasan pengendali");
});

test("Cocok tidak terkirim ganda; gagal mengaktifkan kembali; Tidak cocok menutup dialog", async () => {
  const m = await open();
  let fail = true;
  await remount(m, base(), { pairing_confirm: () => { if (fail) throw { code: "x", message: "Gagal kirim" }; } });
  m.ipc.emit(PAIRING, prompt());
  const acc = () => q(m, '[data-action="pair-accept"]');
  acc().click(); acc().click();
  assert.equal(cmds(m, "pairing_confirm").length, 1);
  assert.equal(acc().getAttribute("disabled"), "");
  await tick();
  assert.equal(q(m, '[role="status"]').textContent, "Gagal kirim");
  assert.equal(q(m, '[role="dialog"]').querySelector("[data-pair-error]").textContent, "Gagal kirim");
  assert.ok(acc().getAttribute("disabled") === null, "Cocok aktif lagi");
  fail = false;
  q(m, '[data-action="pair-reject"]').click();
  await tick();
  assert.equal(cmds(m, "pairing_confirm").length, 2);
  assert.ok(q(m, '[role="dialog"]') === null, "dialog harus tertutup");
});

test("nama tak tepercaya hanya lewat textContent; field opsional null aman", async () => {
  const evil = '<img src=x onerror="alert(1)">';
  const s = base();
  s.peers[0].name = evil; s.peers[0].caps = null; s.peers[0].options = null;
  s.peers[0].my_perms = null; s.peers[0].their_perms = null; s.peers[0].route = null;
  s.candidates[0].name = evil; s.candidates[0].addresses = null;
  const m = await open(s);
  assert.equal(q(m, `[data-peer="${P3}"] [data-field="name"]`).textContent, evil);
  assert.equal(q(m, '[data-candidate="0"] [data-field="name"]').textContent, evil);
  assert.equal(qa(m, "img").length, 0);
  assert.match(q(m, `[data-peer="${P3}"] [data-field="caps"]`).textContent, /unknown/);
  m.ipc.emit(PAIRING, prompt({ name: evil }));
  assert.equal(qa(m, "img").length, 0);
  assert.equal(q(m, '[data-field="peer_name"]').textContent, `Device name: ${evil}`);
});

test("errors without detail use the English fallback", async () => {
  const m = await open();
  await remount(m, base(), { peer_disconnect: () => { throw {}; } });
  q(m, `[data-peer="${P3}"] [data-action="disconnect"]`).click();
  await tick();
  assert.equal(q(m, '[role="status"]').textContent, "Something went wrong.");
});

test("fokus pulih setelah render ulang; hitung mundur tidak mengganti tombol", async () => {
  mock.timers.enable({ apis: ["Date", "setInterval"], now: 1795949950000 });
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); };
  try {
    const m = await open();
    const closeBtn = q(m, '[data-action="pairing-close"]');
    mock.timers.tick(3000);
    assert.ok(q(m, '[data-action="pairing-close"]') === closeBtn, "tombol tidak boleh dibangun ulang");
    assert.match(q(m, '[data-field="countdown"]').textContent, /47 s/);
    const details = () => q(m, `[data-peer="${P3}"] details`);
    assert.ok(!details().hasAttribute("open"));
    details().setAttribute("open", "");
    const old = q(m, `[data-peer="${P3}"] [data-option="auto_connect"]`);
    old.closest = (sel) => (sel === "[data-peer]" ? q(m, `[data-peer="${P3}"]`) : null);
    m.root.ownerDocument.activeElement = old;
    focused.length = 0;
    const renamed = base();
    renamed.peers[0].name = "Office desktop";
    m.panel.update(renamed);
    assert.ok(details().hasAttribute("open"), "izin tetap terbuka setelah pembaruan perangkat");
    assert.ok(!q(m, `[data-peer="${P2}"] details`).hasAttribute("open"));
    const fresh = q(m, `[data-peer="${P3}"] [data-option="auto_connect"]`);
    assert.ok(fresh !== old);
    assert.ok(focused.length === 1 && focused[0] === fresh);
    m.panel.unmount();
  } finally { delete Element.prototype.focus; mock.timers.reset(); }
});

// ---- perbaikan putaran 1: M-1/M-2/M-3, m-5/m-6/m-7, n-9/n-11
// Harness tidak punya closest/focus/Tab: pasang di prototipe selama satu tes.
async function withDom(fn) {
  const focused = [];
  const hadClosest = Object.hasOwn(Element.prototype, "closest");
  Element.prototype.focus = function () { focused.push(this); };
  Element.prototype.closest = function (sel) {
    for (let n = this; n; n = n.parent) if (n._matches(sel)) return n;
    return null;
  };
  try { await fn(focused); } finally { delete Element.prototype.focus; if (!hadClosest) delete Element.prototype.closest; }
}
const TAB = (shift = false) => ({ key: "Tab", shiftKey: shift, flag: {}, preventDefault() { this.flag.p = true; } });

test("permintaan pemasangan ditampilkan di dialog tanpa pemberitahuan kedua", async () => {
  const seen = [];
  const m = await open(base(), { notify: (t, o) => seen.push([t, o]) });
  m.ipc.emit(PAIRING, prompt({ name: "Office PC" }));
  m.ipc.emit(PAIRING, prompt({ attempt: 4, name: "Laptop", initiator: true }));
  assert.deepEqual(seen, []);
  assert.match(q(m, '[data-field="peer_name"]').textContent, /Laptop/);
  const bare = await open(base(), { notify: undefined });
  bare.ipc.emit(PAIRING, prompt());
  assert.ok(q(bare, '[role="dialog"]'));
  bare.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: false, peer: null, why: "failed" });
});

test("M-1: dialog tetap di DOM panel saat section disembunyikan dan benar saat ditampilkan lagi", async () => {
  const m = await open();
  m.root.hidden = true;
  m.ipc.emit(PAIRING, prompt({ code: "135790" }));
  m.panel.update(base());
  m.root.hidden = false;
  assert.equal(q(m, '[data-field="code"]').textContent, "135790");
  assert.ok(q(m, '[data-action="pair-accept"]') && q(m, '[data-action="pair-reject"]'));
  q(m, '[data-action="pair-accept"]').click();
  await tick();
  assert.equal(cmds(m, "pairing_confirm")[0].args.attempt, 3);
});

test("M-2: hasil gagal tanpa prompt (pair_with -> attempt 7) tetap tampil; notify hanya bila panel tersembunyi", async () => {
  const seen = [];
  const m = await open(base(), { notify: (t, o) => seen.push([t, o]) });
  await remount(m, base(), { pair_with: () => ({ attempt: 7 }) });
  q(m, '[data-candidate="0"] [data-action="pair"]').click();
  await tick();
  assert.match(q(m, '[role="status"]').textContent, /Pairing with/);
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 7, ok: false, peer: null, why: "closed" });
  assert.equal(q(m, '[role="status"]').textContent, "Pairing failed: the pairing window was closed");
  // Panel terlihat: baris status sudah diumumkan; pemberitahuan shell tidak menggandakannya.
  assert.deepEqual(seen, []);
  m.root.hidden = true;
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 7, ok: false, peer: null, why: "closed" });
  assert.deepEqual(seen.at(-1), ["Pairing failed: the pairing window was closed", { panel: "devices" }]);
  m.root.hidden = false;
  assert.ok(!q(m, '[role="dialog"]'));
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 8, ok: true, peer: P3, why: null });
  assert.equal(q(m, '[role="status"]').textContent, "Pairing succeeded");
});

test("M-2: hasil attempt lain tidak menutup dialog yang sedang terbuka", async () => {
  const m = await open();
  m.ipc.emit(PAIRING, prompt({ attempt: 3 }));
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 7, ok: false, peer: null, why: "rejected" });
  assert.ok(q(m, '[role="dialog"]'));
  assert.equal(q(m, '[role="status"]').textContent, "", "ignore unrelated results during an active request");
});

test("M-3: dua perubahan izin beruntun tanpa update -> panggilan kedua memuat keduanya", async () => {
  const m = await open();
  const row = () => q(m, `[data-peer="${P3}"]`);
  const a = row().querySelector('[data-perm="control"]'); a.checked = false; a.dispatch("change");
  const b = row().querySelector('[data-perm="broadcast"]'); b.checked = false; b.dispatch("change");
  await tick();
  const calls = cmds(m, "peer_set_perms").map((c) => c.args.perms);
  assert.equal(calls[0].control, false);
  assert.equal(calls[0].broadcast, true);
  assert.equal(calls[1].control, false);
  assert.equal(calls[1].broadcast, false);
  assert.equal(Object.keys(calls[1]).length, 6);
});

test("rapid edits wait for the previous save per device and keep the latest choices", async () => {
  const m = await open();
  const saves = [];
  const save = () => new Promise((resolve, reject) => saves.push({ resolve, reject }));
  await remount(m, base(), { peer_set_perms: save, peer_set_options: save });
  const uncheck = (group, field) => {
    const input = q(m, `[data-peer="${P3}"] [data-${group}="${field}"]`);
    input.checked = false;
    input.dispatch("change");
  };
  uncheck("perm", "control");
  uncheck("perm", "broadcast");
  uncheck("perm", "clip_read");
  uncheck("option", "auto_connect");
  uncheck("option", "swap_ctrl_cmd");
  assert.equal(saves.length, 2, "the two independent groups can save concurrently");
  saves[0].resolve();
  saves[1].resolve();
  await tick();
  assert.equal(saves.length, 4);
  assert.deepEqual(cmds(m, "peer_set_perms")[1].args.perms, {
    ...base().peers[0].my_perms, control: false, broadcast: false, clip_read: false,
  });
  assert.equal(cmds(m, "peer_set_options")[1].args.auto_connect, false);
  saves[3].resolve();
  saves[2].reject({ message: "Save failed" });
  await tick();
  assert.equal(q(m, '[data-perm="control"]').checked, false, "the first save succeeded before the snapshot");
  assert.equal(q(m, '[data-perm="broadcast"]').checked, true);
  assert.equal(q(m, '[role="status"]').textContent, "Save failed");
  m.panel.unmount();
});

test("an old snapshot matching a quick undo cannot hide a failed save", async () => {
  const m = await open();
  const saves = [];
  await remount(m, base(), { peer_set_perms: () => new Promise((resolve, reject) => saves.push({ resolve, reject })) });
  const control = () => q(m, '[data-perm="control"]');
  control().checked = false;
  control().dispatch("change");
  control().checked = true;
  control().dispatch("change");
  m.panel.update(base());
  saves[0].resolve();
  await tick();
  m.panel.update(base());
  saves[1].reject({ message: "Could not undo" });
  await tick();
  assert.equal(control().checked, false);
  assert.equal(q(m, '[role="status"]').textContent, "Could not undo");
  m.panel.unmount();
});

test("forgetting a peer invalidates queued settings and any late replies, even if paired again", async () => {
  const m = await open();
  let finish;
  await remount(m, base(), { peer_set_perms: () => new Promise(resolve => { finish = resolve; }) });
  const old = q(m, '[data-perm="control"]');
  old.checked = false;
  old.dispatch("change");
  const next = q(m, '[data-perm="broadcast"]');
  next.checked = false;
  next.dispatch("change");
  m.panel.update({ ...base(), peers: [] });
  m.panel.update(base());
  finish();
  await tick();
  old.dispatch("change");
  assert.equal(cmds(m, "peer_set_perms").length, 1);
  assert.equal(q(m, '[data-perm="control"]').checked, true);
  assert.equal(q(m, '[role="status"]').textContent, "");
  m.panel.unmount();
});

test("M-3: perubahan izin gagal mengembalikan kotak centang ke nilai state", async () => {
  const m = await open();
  await remount(m, base(), { peer_set_perms: () => { throw { code: "x", message: "failed" }; } });
  const cb = q(m, `[data-peer="${P3}"] [data-perm="control"]`);
  assert.equal(base().peers[0].my_perms.control, true);
  cb.checked = false; cb.dispatch("change");
  await tick();
  assert.equal(q(m, `[data-peer="${P3}"] [data-perm="control"]`).checked, true);
  assert.equal(q(m, '[role="status"]').textContent, "failed");
});

test("M-3: opsi beruntun memuat keduanya; opsi gagal dikembalikan", async () => {
  const m = await open();
  const row = () => q(m, `[data-peer="${P3}"]`);
  const a = row().querySelector('[data-option="auto_connect"]'); a.checked = false; a.dispatch("change");
  const b = row().querySelector('[data-option="swap_ctrl_cmd"]'); b.checked = false; b.dispatch("change");
  await tick();
  assert.deepEqual(cmds(m, "peer_set_options")[1].args, { peer: P3, auto_connect: false, swap_ctrl_cmd: false });
  await remount(m, base(), { peer_set_options: () => { throw { code: "x", message: "failed" }; } });
  const c = q(m, `[data-peer="${P3}"] [data-option="auto_connect"]`);
  const was = c.checked;
  c.checked = !was; c.dispatch("change");
  await tick();
  assert.equal(q(m, `[data-peer="${P3}"] [data-option="auto_connect"]`).checked, was);
});

test("m-5: fokus awal dialog = dialog, bukan Cocok; Enter tidak mengirim apa pun", async () => {
  await withDom(async (focused) => {
    const m = await open();
    focused.length = 0;
    m.ipc.emit(PAIRING, prompt());
    const last = focused.at(-1);
    assert.equal(last.getAttribute("role"), "dialog");
    assert.ok(!focused.some((e) => e.getAttribute("data-action") === "pair-accept"));
    await tick();
    assert.equal(cmds(m, "pairing_confirm").length, 0);
  });
});

test("m-6: fokus pulih untuk jendela pemasangan, kandidat, kembali, lupakan", async () => {
  await withDom(async (focused) => {
    mock.timers.enable({ apis: ["Date", "setInterval"], now: 1795949950000 });
    try {
      const m = await open();
      let revision = 0;
      const check = (find, label) => {
        const old = find();
        assert.ok(old, `${label}: elemen ada`);
        m.root.ownerDocument.activeElement = old;
        focused.length = 0;
        const changed = base();
        changed.peers[0].name = `Office PC ${++revision}`;
        m.panel.update(changed);
        const fresh = find();
        assert.ok(fresh !== old, `${label}: dibangun ulang`);
        assert.ok(focused.length === 1 && focused[0] === fresh, label);
      };
      check(() => q(m, '[data-action="pairing-close"]'), "Tutup jendela");
      // Kandidat yang tidak berubah tidak dibangun ulang: elemen dan fokusnya tetap.
      {
        const pair = q(m, '[data-candidate="0"] [data-action="pair"]');
        m.root.ownerDocument.activeElement = pair;
        focused.length = 0;
        m.panel.update(base());
        assert.ok(q(m, '[data-candidate="0"] [data-action="pair"]') === pair, "Pasangkan: dipertahankan");
        assert.ok(focused.length === 0, "Pasangkan: tidak difokus ulang");
      }
      assert.ok(!q(m, '[data-action="focus-local"]'));
      // Seperti pengguna: rincian dibuka dulu (kontrol di rincian tertutup tidak dapat difokus).
      q(m, `[data-peer="${P3}"] details`).setAttribute("open", "");
      q(m, `[data-peer="${P3}"] [data-action="forget"]`).click();
      check(() => q(m, '[data-action="forget-confirm"]'), "Yes, forget device");
      check(() => q(m, '[data-action="forget-cancel"]'), "Cancel");
      const closed = base(); closed.pairing = { open_until: null, attempts_left: 0, closed_reason: "closed" };
      m.panel.update(closed);
      const old = q(m, '[data-action="pairing-open"]');
      m.root.ownerDocument.activeElement = old;
      focused.length = 0;
      closed.pairing.closed_reason = "expired";
      m.panel.update(closed);
      assert.ok(focused.length === 1 && focused[0] === q(m, '[data-action="pairing-open"]'));
      m.panel.unmount();
    } finally { mock.timers.reset(); }
  });
});

test("m-7: Tidak cocok selalu menutup dialog walau pairing_confirm gagal", async () => {
  const m = await open();
  await remount(m, base(), { pairing_confirm: () => { throw { code: "attempt_tidak_dikenal", message: "attempt tidak dikenal" }; } });
  m.ipc.emit(PAIRING, prompt());
  q(m, '[data-action="pair-reject"]').click();
  await tick();
  assert.ok(!q(m, '[role="dialog"]'));
  assert.equal(q(m, '[role="status"]').textContent, "attempt tidak dikenal");
  assert.equal(cmds(m, "pairing_confirm").length, 1);
});

const ESC = () => ({ key: "Escape", flag: {}, preventDefault() { this.flag.p = true; } });
const focusDialog = (m) => { m.root.ownerDocument.activeElement = q(m, '[role="dialog"]'); };

for (const os of ["windows", "macos", "linux"]) for (const initiator of [false, true]) {
  test(`pairing freezes the submitted permissions and supports retry (${os}, initiator=${initiator})`, () => withDom(async (focused) => {
    const m = await open(base(), { os });
    let fail;
    await remount(m, base(), { pairing_confirm: () => new Promise((_, reject) => { fail = reject; }) });
    const event = prompt({ initiator });
    m.ipc.emit(PAIRING, event);
    const controls = qa(m, "[data-dperm]");
    for (const input of controls) {
      input.checked = !input.checked;
      input.dispatch("change");
    }
    const submitted = flags(m, "data-dperm");
    const accept = q(m, '[data-action="pair-accept"]');
    accept.click();
    accept.click();
    m.ipc.emit(PAIRING, event);
    assert.equal(cmds(m, "pairing_confirm").length, 1);
    const { perms, make_controller } = cmds(m, "pairing_confirm")[0].args;
    assert.deepEqual(submitted, initiator ? { ...perms, make_controller } : perms);
    assert.match(q(m, '[id="dev-pair-wait"]').textContent, /Closing this dialog keeps pairing in progress/);
    assert.ok(controls.every((input) => input.disabled && input.hasAttribute("disabled")));
    const alternate = q(m, '[data-preset="shared"]')?.closest("details");
    if (os === "linux") assert.equal(alternate, undefined);
    else assert.equal(alternate.hidden, true);
    for (const input of controls) {
      input.checked = !input.checked;
      input.dispatch("change");
    }
    assert.deepEqual(flags(m, "data-dperm"), submitted);
    m.doc.activeElement = q(m, '[data-action="pair-close"]');
    m.doc.dispatch("keydown", TAB());
    assert.ok(focused.at(-1) === q(m, '[data-field="customize"] summary'));
    fail({ message: "Try again" });
    await tick();
    assert.ok(focused.at(-1) === q(m, '[role="dialog"]'));
    if (os !== "linux") assert.equal(alternate.hidden, false);
    assert.ok(controls.every((input) => !input.disabled && !input.hasAttribute("disabled")));
    const control = q(m, '[data-dperm="control"]');
    control.checked = !control.checked;
    control.dispatch("change");
    q(m, '[data-action="pair-accept"]').click();
    assert.equal(cmds(m, "pairing_confirm")[1].args.perms.control, !submitted.control);
    m.panel.unmount();
  }));
}

test("a failed confirmation after Close restores the same code and choices for an explicit retry", async () => {
  for (const hidden of [false, true]) {
    const shown = [];
    const m = await open(base(), { show: panel => { shown.push(panel); m.root.hidden = false; } });
    let reject;
    await remount(m, base(), { pairing_confirm: () => new Promise((_, fail) => { reject = fail; }) });
    m.ipc.emit(PAIRING, prompt({ supports_requests: true }));
    m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { files: true, clipboard: true } });
    q(m, '[data-preset="files"]').click();
    q(m, '[data-action="pair-accept"]').click();
    q(m, '[data-action="pair-close"]').click();
    m.root.hidden = hidden;
    reject({ message: "Could not confirm. Try again." });
    await tick();
    assert.ok(q(m, '[role="dialog"]'));
    assert.deepEqual(shown, hidden ? ["devices"] : []);
    assert.equal(q(m, '[data-field="code"]').textContent, "482913");
    assert.equal(q(m, "[data-pair-error]").textContent, "Could not confirm. Try again.");
    assert.equal(q(m, '[data-preset="files"]').getAttribute("aria-pressed"), "false");
    assert.equal(q(m, '[data-preset="text"]').getAttribute("aria-pressed"), "true");
    assert.equal(cmds(m, "pairing_confirm").length, 1);
    q(m, '[data-action="pair-accept"]').click();
    assert.deepEqual(cmds(m, "pairing_confirm")[1].args, cmds(m, "pairing_confirm")[0].args);
    m.panel.unmount();
  }
});

test("a late command failure cannot restore a closed dialog after a final pairing result", async () => {
  const m = await open();
  let reject;
  await remount(m, base(), { pairing_confirm: () => new Promise((_, fail) => { reject = fail; }) });
  m.ipc.emit(PAIRING, prompt());
  q(m, '[data-action="pair-accept"]').click();
  q(m, '[data-action="pair-close"]').click();
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: false, why: "expired" });
  reject({ message: "Late failure" });
  await tick();
  assert.ok(!q(m, '[role="dialog"]'));
  assert.match(q(m, '[role="status"]').textContent, /code expired/);
  m.panel.unmount();
});

test("a previous pairing response cannot unlock or overwrite a newer confirmation", async () => {
  const m = await open();
  const failures = [];
  await remount(m, base(), { pairing_confirm: () => new Promise((_, reject) => failures.push(reject)) });
  m.ipc.emit(PAIRING, prompt());
  q(m, '[data-action="pair-accept"]').click();
  q(m, '[data-action="pair-close"]').click();
  m.ipc.emit(PAIRING, prompt({ attempt: 4, initiator: true }));
  q(m, '[data-action="pair-accept"]').click();
  failures[0]({ message: "Old error" });
  await tick();
  assert.ok(qa(m, "[data-dperm]").every((input) => input.disabled));
  assert.equal(q(m, "[data-pair-error]").textContent, "");
  assert.doesNotMatch(q(m, '[role="status"]').textContent, /Old error/);
  assert.equal(cmds(m, "pairing_confirm").length, 2);
  m.panel.unmount();
});

test("first use puts pairing before optional setup and keeps addresses behind a disclosure", () => withDom(async (focused) => {
  const s = base();
  s.pairing = {};
  s.peers = [];
  s.me.controller = false;
  s.me.listening = true;
  s.me.addresses = ["192.168.1.21"];
  const m = await open(s);
  const window = q(m, '[data-section="pairing-window"]');
  assert.ok(window.parent.children[0] === q(m, '[data-section="candidates"]'));
  assert.ok(!window.parent.hidden);
  assert.ok(q(m, '[data-action="add-device"]').hidden);
  assert.ok(!q(m, '[data-action="find-nearby"]'));
  assert.ok(m.panel.showAddDevice() === q(m, '[data-candidate="0"] [data-action="pair"]'));
  assert.equal(cmds(m, "pairing_open").length, 0);
  assert.match(q(m, '[data-field="local-code"]').textContent, /11111111/);
  assert.equal(q(m, '[data-field="local-id"]').textContent, s.me.id);
  assert.ok(!window.querySelector("details").hasAttribute("open"));
  assert.ok(window.querySelector("input[readonly]"));
  assert.ok(q(m, '[data-action="pairing-open"]'));
  m.panel.unmount();
}));

test("m-7: Escape = Tidak cocok sebelum menunggu hasil", async () => {
  const m = await open();
  m.ipc.emit(PAIRING, prompt());
  focusDialog(m);
  m.root.ownerDocument.dispatch("keydown", { key: "Escape" });
  await tick();
  assert.ok(!q(m, '[role="dialog"]'));
  const c = cmds(m, "pairing_confirm");
  assert.equal(c.length, 1);
  assert.equal(c[0].args.accept, false);
  m.root.ownerDocument.dispatch("keydown", { key: "Escape" });
  assert.equal(cmds(m, "pairing_confirm").length, 1);
});

test("m-R1: within() menelusuri parentNode (DOM nyata): Escape dari anak dialog = Tidak cocok sekali", async () => {
  const m = await open();
  m.ipc.emit(PAIRING, prompt());
  // Simpul DOM-nyata tanpa `parent` harness: hanya jalur parentNode yang mencapai dialog.
  m.root.ownerDocument.activeElement = { parentNode: q(m, '[role="dialog"]') };
  const e = ESC(); m.root.ownerDocument.dispatch("keydown", e);
  await tick();
  assert.ok(e.flag.p === true, "Escape ditangani");
  const c = cmds(m, "pairing_confirm");
  assert.ok(c.length === 1, "pairing_confirm tepat sekali");
  assert.ok(c[0].args.accept === false, "accept=false");
});

test("m-7: setelah Cocok ada tombol Tutup lokal dan Escape menutup tanpa kirim lagi", async () => {
  const m = await open();
  await remount(m, base(), { pairing_confirm: () => new Promise(() => {}) });
  m.ipc.emit(PAIRING, prompt());
  assert.ok(!q(m, '[data-action="pair-close"]'));
  q(m, '[data-action="pair-accept"]').click();
  assert.equal(q(m, '[data-action="pair-accept"]').getAttribute("disabled"), "");
  assert.equal(q(m, '[data-action="pair-reject"]').getAttribute("disabled"), "");
  focusDialog(m);
  m.root.ownerDocument.dispatch("keydown", { key: "Escape" });
  assert.ok(!q(m, '[role="dialog"]'));
  assert.equal(cmds(m, "pairing_confirm").length, 1);
  m.ipc.emit(PAIRING, prompt({ attempt: 5 }));
  q(m, '[data-action="pair-accept"]').click();
  q(m, '[data-action="pair-close"]').click();
  assert.ok(!q(m, '[role="dialog"]'));
});

test("m-7: Tab dan Shift+Tab terkurung di dalam dialog", async () => {
  await withDom(async (focused) => {
    const m = await open();
    const doc = m.root.ownerDocument;
    m.ipc.emit(PAIRING, prompt());
    const first = q(m, '[data-preset="control"]'), last = q(m, '[data-action="pair-reject"]');
    doc.activeElement = last;
    let e = TAB(); focused.length = 0; doc.dispatch("keydown", e);
    assert.ok(e.flag.p); assert.ok(focused.length === 1 && focused[0] === first);
    doc.activeElement = first;
    e = TAB(true); focused.length = 0; doc.dispatch("keydown", e);
    assert.ok(e.flag.p); assert.ok(focused.length === 1 && focused[0] === last);
    doc.activeElement = q(m, '[role="dialog"]');
    e = TAB(true); focused.length = 0; doc.dispatch("keydown", e);
    assert.ok(focused.length === 1 && focused[0] === last);
    doc.activeElement = q(m, '[data-dperm="broadcast"]');
    e = TAB(); focused.length = 0; doc.dispatch("keydown", e);
    assert.ok(!e.flag.p);
  });
});

test("n-9: izin dari lawan jelas arahnya", async () => {
  const s = base();
  s.peers[0].their_perms = { control: false, broadcast: false, clip_read: false, clip_write: false, files_send: true, files_receive: true };
  const m = await open(s);
  const grants = q(m, `[data-peer="${P3}"] [data-field="their_perms"]`);
  assert.equal(grants.querySelector("strong").textContent, "Access granted by Office PC");
  assert.deepEqual(grants.querySelectorAll("li").map(item => item.textContent),
    ["receive files from Office PC", "send files to Office PC"]);
});

test("Pairing uses English terminology in visible and accessible labels", async () => {
  const s = base(); s.peers[0].pending_pair = true;
  s.pairing = { open_until: null, attempts_left: 0, closed_reason: "closed" };
  const m = await open(s);
  m.ipc.emit(PAIRING, prompt({ initiator: true }));
  assert.equal(q(m, '[data-state="pending"]').textContent, "Waiting for pairing confirmation");
  const dialog = q(m, '[role="dialog"]');
  assert.equal(dialog.querySelector('[id="dev-dlg-title"]').textContent, "Compare pairing codes");
  const digits = dialog.querySelector('[data-field="code"]');
  assert.equal(digits.getAttribute("aria-hidden"), "true");
  assert.equal(digits.parent.querySelector('[class="sr-only"]').textContent, "Pairing code 4 8 2 9 1 3");
  const w = await open();
  assert.equal(q(w, '[id="dev-h-win"]').textContent, "Incoming pairing");
});

// ---- perbaikan putaran 2: M-N1, M-N2, m-N3
test("M-N1: section tersembunyi, fokus di panel lain: Escape tidak menolak pemasangan", async () => {
  const m = await open();
  m.ipc.emit(PAIRING, prompt());
  const other = m.doc.createElement("input");
  m.root.parent.append(other); // misalnya isian di section lain
  m.root.hidden = true;
  m.doc.activeElement = other;
  let e = ESC(); m.doc.dispatch("keydown", e);
  await tick();
  assert.ok(!e.flag.p, "preventDefault tidak boleh dipanggil");
  assert.equal(cmds(m, "pairing_confirm").length, 0);
  assert.ok(q(m, '[role="dialog"]') !== null, "dialog tetap ada");
  focusDialog(m); // hanya mungkin di harness: section hidden tetap tidak bereaksi
  e = ESC(); m.doc.dispatch("keydown", e);
  await tick();
  assert.ok(!e.flag.p);
  assert.equal(cmds(m, "pairing_confirm").length, 0);
});

test("M-N1: section tersembunyi: Tab tidak dibajak dan tidak memindah fokus", async () => {
  await withDom(async (focused) => {
    const m = await open();
    m.ipc.emit(PAIRING, prompt());
    const other = m.doc.createElement("input");
    m.root.parent.append(other);
    m.root.hidden = true;
    m.doc.activeElement = other;
    for (const shift of [false, true]) {
      const e = TAB(shift); focused.length = 0; m.doc.dispatch("keydown", e);
      assert.ok(!e.flag.p, `shift=${shift}: preventDefault tidak boleh dipanggil`);
      assert.equal(focused.length, 0);
    }
  });
});

test("M-N1: section terlihat, fokus di luar dialog: Tab dan Escape tidak bereaksi", async () => {
  await withDom(async (focused) => {
    const m = await open();
    m.ipc.emit(PAIRING, prompt());
    m.doc.activeElement = q(m, `[data-peer="${P2}"] [data-action="connect"]`);
    const t = TAB(); focused.length = 0; m.doc.dispatch("keydown", t);
    assert.ok(!t.flag.p, "Tab dari luar tidak ditarik ke dialog");
    assert.equal(focused.length, 0);
    const e = ESC(); m.doc.dispatch("keydown", e);
    await tick();
    assert.ok(!e.flag.p);
    assert.equal(cmds(m, "pairing_confirm").length, 0);
  });
});

test("m-N3: state basi di antara dua sakelar tidak menghidupkan lagi izin/opsi yang dicabut", async () => {
  const m = await open();
  const row = () => q(m, `[data-peer="${P3}"]`);
  const a = row().querySelector('[data-perm="control"]'); a.checked = false; a.dispatch("change");
  m.panel.update(base()); // state lama: control masih true
  assert.equal(row().querySelector('[data-perm="control"]').checked, false);
  const b = row().querySelector('[data-perm="broadcast"]'); b.checked = false; b.dispatch("change");
  await tick();
  assert.deepEqual(cmds(m, "peer_set_perms").map((c) => c.args.perms.control), [false, false]);
  const o = row().querySelector('[data-option="auto_connect"]'); o.checked = false; o.dispatch("change");
  m.panel.update(base());
  const w = row().querySelector('[data-option="swap_ctrl_cmd"]'); w.checked = false; w.dispatch("change");
  await tick();
  assert.deepEqual(cmds(m, "peer_set_options").map((c) => c.args.auto_connect), [false, false]);
  // state memuat nilai terkirim -> pending dilepas; perubahan dari luar sesudahnya diikuti
  const caught = base();
  Object.assign(caught.peers[0].my_perms, { control: false, broadcast: false });
  Object.assign(caught.peers[0].options, { auto_connect: false, swap_ctrl_cmd: false });
  m.panel.update(caught);
  m.panel.update(base());
  assert.equal(row().querySelector('[data-perm="control"]').checked, true);
  assert.equal(row().querySelector('[data-option="auto_connect"]').checked, true);
});

// M-N2: asersi equal/deepEqual atas elemen DOM tiruan, bila gagal, membuat diff Myers Node
// membengkak (~8·N² byte). Pola itu tidak boleh kembali di tes panel WS-50.
const A = "assert.";
const EQ = String.raw`assert\.(?:equal|strictEqual|deepEqual|deepStrictEqual|notEqual|notStrictEqual|notDeepEqual|notDeepStrictEqual)\(`;
const ELEM = String.raw`(?:(?:q|qa|btn|row)\([^()]*\)|null\b|focused\b|fresh\b|old\b|closeBtn\b|first\b|last\b|dlg\b)(?!\s*[.(\[])`;
const BAD = new RegExp(`${EQ}(?:\\s*${ELEM}|[^;\\n]*?,\\s*${ELEM})`);
test("M-N2: tes WS-50 tidak memakai assert.equal/deepEqual atas elemen", () => {
  for (const bad of [A + "equal(q(m, '[role=\"dialog\"]'), null);", A + "equal(q(m, 'x'), closeBtn);",
    A + "deepEqual(focused, [fresh]);", A + "notEqual(fresh, old);", A + "equal(btn(m, \"bluetooth\"), b);"]) {
    assert.ok(BAD.test(bad), `penjaga harus menangkap: ${bad}`);
  }
  for (const ok of [A + "equal(q(m, 'x').textContent, \"482913\");", A + "equal(last.getAttribute(\"role\"), \"dialog\");",
    A + "equal(qa(m, \"[data-peer]\").length, 2);"]) {
    assert.ok(!BAD.test(ok), `penjaga salah tangkap: ${ok}`);
  }
  const hits = [];
  for (const f of ["devices.test.mjs", "onboarding.test.mjs"]) {
    fs.readFileSync(new URL(f, import.meta.url), "utf8").split("\n").forEach((l, i) => { if (BAD.test(l)) hits.push(`${f}:${i + 1}`); });
  }
  assert.ok(hits.length === 0, `asersi atas elemen: ${hits.join(", ")}`);
});

// ---- WS-40/S3: K-23 dialog basi, K-18 n-R2 permintaan berganti
test("K-23: dialog menyatakan bisa basi sampai 120 detik dan menyetujui dialog basi tidak memasangkan", async () => {
  const m = await open();
  m.ipc.emit(PAIRING, prompt());
  const t = q(m, '[data-field="stale_note"]').textContent;
  assert.ok(/120 seconds/.test(t) && /declines/.test(t) && /has no effect/.test(t));
  m.panel.unmount();
});

test("n-R2: permintaan berganti memberi penanda dan menahan Cocok 1 detik; Tidak cocok tetap bisa", async () => {
  mock.timers.enable({ apis: ["setTimeout", "setInterval", "Date"], now: 1795949950000 });
  try {
    const m = await open();
    m.ipc.emit(PAIRING, prompt({ attempt: 3 }));
    assert.ok(q(m, '[data-field="changed_note"]') === null);
    assert.ok(q(m, '[data-action="pair-accept"]').getAttribute("aria-disabled") === null);
    m.ipc.emit(PAIRING, prompt({ attempt: 3 })); // attempt sama: bukan pergantian
    assert.ok(q(m, '[data-field="changed_note"]') === null);
    m.ipc.emit(PAIRING, prompt({ attempt: 4, name: "Lain", code: "111111" }));
    assert.ok(q(m, '[data-field="changed_note"]') !== null);
    const accept = q(m, '[data-action="pair-accept"]');
    assert.equal(accept.getAttribute("aria-disabled"), "true");
    assert.ok(!accept.hasAttribute("disabled"), "tidak boleh disabled: fokus jatuh ke body");
    accept.click();
    assert.equal(cmds(m, "pairing_confirm").filter((c) => c.args.accept).length, 0);
    mock.timers.tick(999);
    assert.equal(q(m, '[data-action="pair-accept"]').getAttribute("aria-disabled"), "true");
    mock.timers.tick(1);
    assert.ok(q(m, '[data-action="pair-accept"]').getAttribute("aria-disabled") === null);
    q(m, '[data-action="pair-accept"]').click();
    await tick();
    const acc = cmds(m, "pairing_confirm").filter((c) => c.args.accept);
    assert.ok(acc.length === 1 && acc[0].args.attempt === 4);
    m.panel.unmount();
  } finally { mock.timers.reset(); }
});

test("n-R2: pergantian ketiga memulai jeda baru; timer lama tidak membuka Cocok lebih awal", async () => {
  mock.timers.enable({ apis: ["setTimeout", "setInterval", "Date"], now: 1795949950000 });
  try {
    const m = await open();
    m.ipc.emit(PAIRING, prompt({ attempt: 3 }));
    m.ipc.emit(PAIRING, prompt({ attempt: 4 }));
    mock.timers.tick(600);
    m.ipc.emit(PAIRING, prompt({ attempt: 5 }));
    mock.timers.tick(500); // timer attempt 4 jatuh tempo, attempt 5 belum
    assert.equal(q(m, '[data-action="pair-accept"]').getAttribute("aria-disabled"), "true");
    mock.timers.tick(500);
    assert.ok(q(m, '[data-action="pair-accept"]').getAttribute("aria-disabled") === null);
    m.panel.unmount();
  } finally { mock.timers.reset(); }
});

test("lencana layout_sync dan banner izin macOS dengan pintasan ke Izin sistem", async () => {
  const shown = [];
  const s = base();
  s.peers[0].caps = ["control_target", "layout_sync"];
  s.os_permissions.accessibility = "denied";
  const m = await open(s, { os: "macos", show: (p) => shown.push(p) });
  assert.match(q(m, `[data-peer="${P3}"] [data-field="caps"]`).textContent, /Layout sync/);
  const banner = q(m, '[data-role="macos-perm-banner"]');
  assert.ok(banner && !banner.hasAttribute("hidden"), "banner macOS tampil saat izin belum aktif");
  q(m, '[data-action="open-onboarding"]').click();
  assert.deepEqual(shown, ["onboarding"]);

  const okState = base();
  for (const k of Object.keys(okState.os_permissions)) okState.os_permissions[k] = "granted";
  m.panel.update(okState);
  assert.equal(banner.hasAttribute("hidden"), true, "banner tersembunyi setelah izin lengkap");
  m.panel.unmount();
});

// ---- audit UI/UX 2 ----
test("label izin menyebut siapa melakukan apa ke siapa", async () => {
  const m = await open();
  const row = q(m, `[data-peer="${P3}"]`);
  const labelOf = (scope, sel) => scope.querySelectorAll("label").find((l) => l.querySelector(sel)).querySelector("span").textContent;
  const label = (k) => labelOf(row, `[data-perm="${k}"]`);
  assert.equal(label("control"), "Allow Office PC to control this computer");
  assert.equal(label("files_send"), "Allow this computer to send files to Office PC");
  assert.equal(label("files_receive"), "Allow Office PC to send files to this computer");
  assert.match(row.querySelector("legend").textContent, /Permissions for Office PC/);
  m.ipc.emit(PAIRING, prompt());
  const d = q(m, '[role="dialog"]');
  assert.equal(labelOf(d, '[data-dperm="control"]'), "Allow Office PC to control this computer");
});

test("Wayland controls follow portal changes and keep the edge route available", async () => {
  const s = controlReadyState();
  s.peers[0].their_perms.control = true;
  s.backends = { session:"wayland", wayland:true, caps:["control_source"] };
  const m = await open(s, { os:"linux" });
  const focus = () => q(m, `[data-peer="${P3}"] [data-action="focus"]`);
  const why = () => q(m, `[data-peer="${P3}"] [data-field="control-why"]`);
  assert.ok(focus().hasAttribute("disabled"));
  assert.match(why().textContent, /Wayland.*right edge of Display 1/);
  m.panel.update({ ...s, backends:{ ...s.backends, caps:[] } });
  assert.match(why().textContent, /Wayland.*capture/i);
  m.panel.update({ ...s, backends:{ session:"x11", caps:["control_source"] } });
  assert.ok(!focus().hasAttribute("disabled"));
  assert.equal(cmds(m, "focus_set").length, 0);
  m.panel.unmount();
});

test("Kendalikan nonaktif dengan alasan bila pasti gagal", async () => {
  const s = controlReadyState();
  s.peers[0].their_perms = { ...s.peers[0].their_perms, control: false };
  const m = await open(s);
  const focus = () => q(m, `[data-peer="${P3}"] [data-action="focus"]`);
  assert.ok(focus().hasAttribute("disabled"));
  const why = q(m, `[data-peer="${P3}"] [data-field="control-why"]`);
  assert.match(why.textContent, /Allow this computer to control Office PC/);
  assert.equal(focus().getAttribute("aria-describedby"), why.getAttribute("id"));
  // Bukan pengendali: alasan sudah ada di petunjuk atas; tombol merujuk ke sana.
  const s2 = controlReadyState();
  s2.me.controller = false;
  s2.peers[0].their_perms = { ...s2.peers[0].their_perms, control: true };
  m.panel.update(s2);
  assert.ok(focus().hasAttribute("disabled"));
  assert.equal(focus().getAttribute("aria-describedby"), "dev-controller-hint");
  assert.ok(!q(m, `[data-peer="${P3}"] [data-field="control-why"]`));
  // Diizinkan dan pengendali: aktif.
  const s3 = controlReadyState();
  s3.peers[0].their_perms = { ...s3.peers[0].their_perms, control: true };
  m.panel.update(s3);
  assert.ok(!focus().hasAttribute("disabled"));
  focus().click();
  await tick();
  assert.equal(cmds(m, "focus_set").length, 1);
});

test("perangkat offline: tanpa Kendalikan mati; Hentikan percobaan mengikuti status engine", async () => {
  const s = base();
  s.peers[1].options = { auto_connect: true, swap_ctrl_cmd: false };
  const m = await open(s);
  const row = () => q(m, `[data-peer="${P2}"]`);
  // Sambung otomatis menyala tetapi engine tidak mencoba (mis. ditahan setelah Hentikan): tanpa tombol.
  assert.ok(!row().querySelector('[data-action="focus"]'));
  assert.ok(!row().querySelector('[data-action="disconnect"]'));
  assert.equal(row().querySelector('[data-field="status"]').textContent, "Disconnected");
  assert.equal(row().querySelector("[data-connection]").textContent, "Reconnect");
  const diagnostics = () => row().querySelector('[data-pane="diagnostics"]');
  assert.ok(!diagnostics().hasAttribute("open"));
  assert.match(diagnostics().querySelector('[data-field="last_error"]').textContent, /connection refused/);
  diagnostics().setAttribute("open", "");
  const s2 = base();
  s2.peers[1].connecting = true;
  m.panel.update(s2);
  assert.deepEqual(row().querySelectorAll('[data-field="status"]').map(n => n.textContent), ["Connecting…"]);
  assert.ok(diagnostics().hasAttribute("open") && !row().querySelector('[data-pane="details"]').hasAttribute("open"));
  const cancel = row().querySelector("[data-connection]");
  assert.ok(!cancel.closest("details"));
  assert.equal(cancel.textContent, "Cancel connection attempt");
  assert.ok(m.panel.showDevice(P2) === cancel);
  row().querySelector('[data-action="disconnect"]').click();
  await tick();
  assert.deepEqual(cmds(m, "peer_disconnect").at(-1).args, { peer: P2 });
  // Percobaan gagal atau dihentikan: engine melaporkan connecting false, tombol hilang.
  m.panel.update(base());
  assert.ok(!row().querySelector('[data-action="disconnect"]'));
  assert.equal(row().querySelector('[data-field="status"]').textContent, "Disconnected");
});

test("Reconnect keeps focus through a retry and ignores a late failure or repeated Enter", () => withDom(async focused => {
  const s = localState();
  const m = await open(s);
  let fail;
  await remount(m, s, { ...NOOPS, peer_connect: () => new Promise((_, reject) => { fail = reject; }) });
  const link = () => q(m, `[data-peer="${P2}"] [data-connection]`);
  m.doc.activeElement = link();
  link().click();
  link().click();
  await tick();
  assert.equal(cmds(m, "peer_connect").length, 1);
  assert.equal(link().getAttribute("aria-disabled"), "true");
  m.panel.update(s);
  link().click();
  assert.equal(cmds(m, "peer_connect").length, 1);
  s.peers[1].connecting = true;
  m.panel.update(s);
  assert.ok(focused.at(-1) === link());
  assert.ok(!link().hasAttribute("aria-disabled"));
  let prevented = false;
  link().dispatch("keydown", { key: "Enter", repeat: true, preventDefault() { prevented = true; } });
  assert.ok(prevented);
  assert.equal(cmds(m, "peer_disconnect").length, 0);
  fail({ message: "Old connection failure" });
  await tick();
  assert.equal(q(m, '[role="status"]').textContent, "");
  assert.equal(link().textContent, "Cancel connection attempt");
  m.panel.unmount();
}));

test("Reconnect does not announce a connection on command acknowledgement alone", async () => {
  const s = localState(), m = await open(s);
  const reconnect = q(m, `[data-peer="${P2}"] [data-connection]`);
  reconnect.click();
  await tick();
  assert.equal(q(m, '[role="status"]').textContent, "");
  assert.equal(q(m, `[data-peer="${P2}"] [data-field="status"]`).textContent, "Disconnected");
  assert.ok(!reconnect.hasAttribute("aria-disabled"));
  await remount(m, s, { peer_connect() { throw { message: "Could not reconnect" }; } });
  q(m, `[data-peer="${P2}"] [data-connection]`).click();
  await tick();
  assert.equal(q(m, '[role="status"]').textContent, "Could not reconnect");
  s.peers[1].online = true;
  m.panel.update(s);
  assert.equal(q(m, '[role="status"]').textContent, "");
  assert.equal(q(m, `[data-peer="${P2}"] [data-field="status"]`).textContent, "Connected");
  m.panel.unmount();
});

test("tombol Kendalikan yang nonaktif tidak mengirim focus_set", async () => {
  const m = await open(localState()); // fixture: PC Kantor belum mengizinkan kendali
  q(m, `[data-peer="${P3}"] [data-action="focus"]`).click();
  await tick();
  assert.equal(cmds(m, "focus_set").length, 0);
});

test("kandidat dengan beberapa alamat: alamat lain bisa dipilih setelah gagal", async () => {
  const s = base();
  s.candidates = [{ name: "Laptop", source: "lan", addresses: ["10.0.0.5", "fe80::9", "192.168.1.30"], paired_hint: false }];
  const m = await open(s);
  const sel = q(m, '[data-candidate="0"] [data-action="address"]');
  assert.deepEqual(sel.children.map((o) => o.getAttribute("value")), ["10.0.0.5", "192.168.1.30", "fe80::9"]);
  q(m, '[data-candidate="0"] [data-action="pair"]').click();
  await tick();
  sel.value = "192.168.1.30";
  sel.dispatch("change");
  m.panel.update(structuredClone(s)); // render ulang tidak melupakan pilihan
  assert.equal(q(m, '[data-candidate="0"] [data-action="address"]').value, "192.168.1.30");
  q(m, '[data-candidate="0"] [data-action="pair"]').click();
  await tick();
  assert.deepEqual(cmds(m, "pair_with").map((c) => c.args.endpoint.value), ["10.0.0.5:24832", "192.168.1.30:24832"]);
});

test("galat tidak diumumkan dua kali saat panel terlihat", async () => {
  const s = base();
  s.peers[0].their_perms = { ...s.peers[0].their_perms, control: true };
  const m = await open(s);
  await remount(m, s, { ...NOOPS, peer_disconnect: () => { throw { code: "x", message: "Gagal memutus." }; } });
  q(m, `[data-peer="${P3}"] [data-action="disconnect"]`).click();
  await tick();
  assert.equal(q(m, 'p[class="dev-status"]').textContent, "Gagal memutus.");
  assert.deepEqual(m.notes, []);
  m.root.hidden = true;
  q(m, `[data-peer="${P3}"] [data-action="disconnect"]`).click();
  await tick();
  assert.deepEqual(m.notes, ["Gagal memutus."]);
});

test("dialog pemasangan: rincian teknis dikelompokkan di Detail keamanan", async () => {
  const m = await open();
  m.ipc.emit(PAIRING, prompt());
  const box = q(m, '[data-field="fingerprint_box"]');
  assert.equal(box.querySelector("summary").textContent, "Security details");
  assert.ok(box.querySelector('[data-field="fingerprint"]'));
  assert.ok(box.querySelector('[data-field="stale_note"]'));
  assert.ok(!box.hasAttribute("open"));
});

test("kandidat dipasangkan lewat alamat IPv4 sebelum link-local", async () => {
  const s = base();
  s.candidates = [{ name: "Laptop", source: "lan", addresses: ["fe80::1", "169.254.2.3", "192.168.1.30"], paired_hint: false }];
  const m = await open(s);
  q(m, '[data-candidate="0"] [data-action="pair"]').click();
  await tick();
  assert.deepEqual(cmds(m, "pair_with")[0].args.endpoint, { type: "ip", value: "192.168.1.30:24832" });
});

test("dua kandidat bernama sama: pilihan alamat tiap baris tidak saling menimpa", async () => {
  const s = base();
  s.candidates = [
    { name: "laptop", source: "lan", addresses: ["10.0.0.1", "laptop-a.ts.net"], paired_hint: false },
    { name: "laptop", source: "lan", addresses: ["10.0.0.2", "laptop-b.ts.net"], paired_hint: false },
  ];
  const m = await open(s);
  const sel = (i) => q(m, `[data-candidate="${i}"] [data-action="address"]`);
  sel(0).value = "laptop-a.ts.net"; sel(0).dispatch("change");
  sel(1).value = "laptop-b.ts.net"; sel(1).dispatch("change");
  m.panel.update(structuredClone(s));
  assert.equal(sel(0).value, "laptop-a.ts.net");
  assert.equal(sel(1).value, "laptop-b.ts.net");
  q(m, '[data-candidate="0"] [data-action="pair"]').click();
  await tick();
  assert.equal(cmds(m, "pair_with").at(-1).args.endpoint.value, "laptop-a.ts.net:24832");
});

test("alamat pilihan bertahan saat discovery menambah alamat atau mengubah urutan kandidat", async () => {
  const s = base();
  const lap = { name: "Laptop", source: "lan", addresses: ["10.0.0.5", "192.168.1.30"], paired_hint: false };
  const other = { name: "Lain", source: "lan", addresses: ["10.0.0.9"], paired_hint: false };
  s.candidates = [lap, other];
  const m = await open(s);
  const row = () => m.root.querySelectorAll("[data-cand-id]").find((r) => r.getAttribute("data-cand-id").startsWith("lan|Laptop|"));
  const sel = () => row().querySelector('[data-action="address"]');
  sel().value = "192.168.1.30"; sel().dispatch("change");
  const s2 = structuredClone(s);
  s2.candidates = [other, { ...lap, addresses: ["10.0.0.5", "192.168.1.30", "10.0.0.6"] }];
  m.panel.update(s2);
  assert.equal(sel().value, "192.168.1.30");
  row().querySelector('[data-action="pair"]').click();
  await tick();
  assert.equal(cmds(m, "pair_with").at(-1).args.endpoint.value, "192.168.1.30:24832");
});

test("fokus pemilih alamat mengikuti kandidat yang sama walau urutan berubah", async () => {
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); this.ownerDocument.activeElement = this; };
  try {
    const s = base();
    const a = { name: "A", source: "lan", addresses: ["10.0.0.1", "10.0.0.2"], paired_hint: false };
    const b = { name: "B", source: "lan", addresses: ["10.0.0.3", "10.0.0.4"], paired_hint: false };
    s.candidates = [a, b];
    const m = await open(s);
    m.panel.showAddDevice();
    const selOf = (name) => m.root.querySelectorAll("[data-cand-id]").find((r) => r.getAttribute("data-cand-id").startsWith(`lan|${name}|`)).querySelector('[data-action="address"]');
    m.root.ownerDocument.activeElement = selOf("A");
    const s2 = structuredClone(s);
    s2.candidates = [b, a];
    m.panel.update(s2);
    assert.ok(focused.at(-1) === selOf("A"), "fokus tetap pada kandidat A");
  } finally {
    delete Element.prototype.focus;
  }
});

test("fokus Pasangkan tidak berpindah ke kandidat lain bernama sama saat daftar berubah", async () => {
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); this.ownerDocument.activeElement = this; };
  try {
    const s = base();
    const lap = (ip) => ({ name: "laptop", source: "lan", addresses: [ip], paired_hint: false });
    s.candidates = [lap("100.64.0.1"), lap("100.64.0.2"), lap("100.64.0.3")];
    const m = await open(s);
    m.panel.showAddDevice();
    const pairOf = (ip) => m.root.querySelectorAll("[data-cand-id]").find((r) => r.getAttribute("data-cand-id").endsWith(`|${ip}`))?.querySelector('[data-action="pair"]');
    m.root.ownerDocument.activeElement = pairOf("100.64.0.2");
    const s2 = structuredClone(s);
    s2.candidates = [lap("100.64.0.2"), lap("100.64.0.3")]; // kandidat pertama offline
    m.panel.update(s2);
    assert.ok(focused.at(-1) === pairOf("100.64.0.2"), "fokus tetap pada kandidat 100.64.0.2");
    const s3 = structuredClone(s);
    s3.candidates = [lap("100.64.0.3")]; // kandidat terfokus hilang
    m.panel.update(s3);
    assert.equal(focused.at(-1).getAttribute("id"), "dev-h-cand", "bukan kandidat lain bernama sama");
  } finally {
    delete Element.prototype.focus;
  }
});

test("fokus pada judul Perangkat terdekat bertahan pada snapshot berikutnya", async () => {
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); this.ownerDocument.activeElement = this; };
  try {
    const s = base();
    const lap = (ip) => ({ name: "laptop", source: "lan", addresses: [ip], paired_hint: false });
    s.candidates = [lap("100.64.0.1"), lap("100.64.0.2")];
    const m = await open(s);
    m.panel.showAddDevice();
    const pair = m.root.querySelectorAll("[data-cand-id]").find((r) => r.getAttribute("data-cand-id").endsWith("|100.64.0.1")).querySelector('[data-action="pair"]');
    m.root.ownerDocument.activeElement = pair;
    const s2 = structuredClone(s);
    s2.candidates = [lap("100.64.0.2")];
    m.panel.update(s2);
    m.panel.update(structuredClone(s2)); // snapshot identik berikutnya
    const heading = m.root.ownerDocument.activeElement;
    assert.equal(heading.getAttribute("id"), "dev-h-cand");
    assert.ok(m.root.contains(heading), "judul yang terfokus adalah elemen yang sedang tampil");
  } finally {
    delete Element.prototype.focus;
  }
});

test("fokus pemilih alamat bertahan saat perangkat yang sama mendapat alamat tambahan", async () => {
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); this.ownerDocument.activeElement = this; };
  try {
    const s = base();
    s.candidates = [{ name: "Laptop", source: "lan", addresses: ["10.0.0.5", "192.168.1.30"], paired_hint: false }];
    const m = await open(s);
    m.panel.showAddDevice();
    const sel = () => q(m, '[data-candidate="0"] [data-action="address"]');
    m.root.ownerDocument.activeElement = sel();
    const s2 = structuredClone(s);
    s2.candidates[0].addresses = ["10.0.0.5", "192.168.1.30", "10.0.0.6"];
    m.panel.update(s2);
    assert.ok(focused.at(-1) === sel(), "fokus tetap pada pemilih alamat perangkat itu");
  } finally {
    delete Element.prototype.focus;
  }
});

test("fokus Kendalikan pindah ke kontrol aktif di baris yang sama saat izin dicabut", async () => {
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); this.ownerDocument.activeElement = this; };
  try {
    const s = localState();
    s.peers[0].their_perms = { ...s.peers[0].their_perms, control: true };
    const m = await open(s);
    m.root.ownerDocument.activeElement = q(m, `[data-peer="${P3}"] [data-action="focus"]`);
    const s2 = structuredClone(s);
    s2.peers[0].their_perms.control = false;
    m.panel.update(s2);
    const now = m.root.ownerDocument.activeElement;
    assert.equal(now.getAttribute("data-action"), "disconnect");
    assert.ok(!now.hasAttribute("disabled"));
  } finally {
    delete Element.prototype.focus;
  }
});

test("pemulihan fokus melewati kontrol di rincian tertutup", async () => {
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); this.ownerDocument.activeElement = this; };
  try {
    const s = localState();
    s.peers[0].their_perms = { ...s.peers[0].their_perms, control: true };
    const m = await open(s);
    // Konfirmasi Lupakan dibiarkan terbuka, lalu rincian ditutup tanpa menjawab.
    q(m, `[data-peer="${P3}"] [data-action="forget"]`).click();
    const det = q(m, `[data-peer="${P3}"] details`);
    det.removeAttribute("open");
    m.root.ownerDocument.activeElement = q(m, `[data-peer="${P3}"] [data-action="focus"]`);
    const s2 = structuredClone(s);
    s2.peers[0].their_perms.control = false;
    m.panel.update(s2);
    const now = m.root.ownerDocument.activeElement;
    assert.equal(now.getAttribute("data-action"), "disconnect", "tombol terlihat di baris yang sama, bukan Batal tersembunyi");
  } finally {
    delete Element.prototype.focus;
  }
});

test("transfer and clipboard progress preserve the actual device controls during a click", async () => {
  const s = base();
  s.pairing = { open_until: null };
  s.candidates = [{ name: "Laptop", source: "lan", addresses: ["10.0.0.5", "192.168.1.30"], paired_hint: false }];
  const m = await open(s);
  const sel = q(m, '[data-candidate="0"] [data-action="address"]');
  const permission = q(m, '[data-perm="control"]');
  const link = q(m, '[data-connection]');
  const pairing = q(m, '[data-action="pairing-open"]');
  const s2 = structuredClone(s);
  s2.transfers = (s2.transfers ?? []).map((t) => ({ ...t, done: (t.done ?? 0) + 1 }));
  s2.clipboard.status = "sending";
  m.panel.update(s2);
  assert.ok(q(m, '[data-perm="control"]') === permission);
  assert.ok(q(m, '[data-connection]') === link);
  assert.ok(pairing && q(m, '[data-action="pairing-open"]') === pairing);
  assert.ok(q(m, '[data-candidate="0"] [data-action="address"]') === sel, "elemen pemilih (dan menunya) dipertahankan");
  const s3 = structuredClone(s2);
  s3.candidates[0].addresses.push("10.0.0.6");
  m.panel.update(s3);
  assert.ok(q(m, '[data-candidate="0"] [data-action="address"]') !== sel, "daftar alamat berubah: dibangun ulang");
});

test("galat saat baris status tergulir keluar layar tampil sebagai pemberitahuan, diumumkan sekali", async () => {
  const seen = [];
  const s = base();
  const m = await open(s, { notify: (t, o) => seen.push([t, o]) });
  const status = q(m, 'p[class="dev-status"]');
  status.getBoundingClientRect = () => ({ top: -486, bottom: -466 }); // tergulir ke atas
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 9, ok: false, peer: null, why: "target_window_closed" });
  assert.equal(seen.length, 1);
  assert.match(seen[0][0], /Allow pairing/);
  assert.equal(status.getAttribute("aria-live"), "off", "baris status tidak ikut mengumumkan");
  assert.match(status.textContent, /Allow pairing/);
  // Terlihat lagi: hanya baris status (live) yang dipakai.
  status.getBoundingClientRect = () => ({ top: 40, bottom: 60 });
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 10, ok: false, peer: null, why: "closed" });
  assert.equal(seen.length, 1);
  assert.equal(status.getAttribute("aria-live"), "polite");
  // Galat perintah langsung mengikuti aturan yang sama.
  status.getBoundingClientRect = () => ({ top: -486, bottom: -466 });
  await remount(m, s, { ...NOOPS, peer_connect: () => { throw { code: "x", message: "Gagal menyambung." }; } });
  q(m, 'p[class="dev-status"]').getBoundingClientRect = () => ({ top: -486, bottom: -466 });
  q(m, `[data-peer="${P2}"] [data-action="connect"]`).click();
  await tick();
  assert.equal(seen.at(-1)[0], "Gagal menyambung.");
});

test("visibilitas status memakai irisan wadah gulir dan viewport; diukur sesudah teks ditulis; pemberitahuan lama ditarik", async () => {
  const seen = [];
  const dismissed = [];
  let seq = 0;
  const s = base();
  const m = await open(s, { notify: (t, o) => { seen.push([t, o]); return ++seq; }, dismiss_notice: (id) => dismissed.push(id) });
  const status = q(m, 'p[class="dev-status"]');
  const main = { getBoundingClientRect: () => ({ top: -391, bottom: 552 }) };
  m.root.closest = (sel) => (sel === "main" ? main : null);
  m.root.ownerDocument.defaultView = { innerHeight: 560 };
  // Jendela sempit: halaman ikut bergulir, status di dalam `main` tetapi di atas viewport.
  status.getBoundingClientRect = () => ({ top: -314, bottom: -294 });
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 9, ok: false, peer: null, why: "target_window_closed" });
  assert.equal(seen.length, 1);
  assert.match(seen[0][0], /Allow pairing/);
  // Baris status kosong tidak tampil (0 × 0); sesudah teks ditulis ia terlihat: tanpa pemberitahuan,
  // diumumkan lewat baris status. Pemberitahuan percobaan sebelumnya ditarik.
  main.getBoundingClientRect = () => ({ top: 10, bottom: 552 });
  status.getBoundingClientRect = () => (status.textContent ? { top: 89, bottom: 109 } : { top: 0, bottom: 0 });
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 10, ok: false, peer: null, why: "failed" });
  assert.equal(seen.length, 1, "tidak ada pemberitahuan baru");
  assert.deepEqual(dismissed, [1], "petunjuk percobaan pertama ditarik");
  assert.equal(status.getAttribute("aria-live"), "polite");
  assert.match(status.textContent, /failed/);
});

test("baris status yang hanya terlihat sebagian dianggap tidak terlihat", async () => {
  const seen = [];
  const m = await open(base(), { notify: (t) => { seen.push(t); return seen.length; } });
  const status = q(m, 'p[class="dev-status"]');
  m.root.closest = (sel) => (sel === "main" ? { getBoundingClientRect: () => ({ top: -200, bottom: 552 }) } : null);
  m.root.ownerDocument.defaultView = { innerHeight: 560 };
  // Kotak masih beririsan 0,625 px dengan viewport, tetapi teksnya sudah di luar layar.
  status.getBoundingClientRect = () => ({ top: -18.535, bottom: 0.625 });
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 9, ok: false, peer: null, why: "failed" });
  assert.equal(seen.length, 1);
  assert.equal(status.getAttribute("aria-live"), "off");
  // Terlihat penuh: hanya baris status.
  status.getBoundingClientRect = () => ({ top: 89, bottom: 109 });
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 10, ok: false, peer: null, why: "failed" });
  assert.equal(seen.length, 1);
  assert.equal(status.getAttribute("aria-live"), "polite");
});

// ---- audit UI/UX 3 ----
test("koneksi masuk mati: Allow pairing nonaktif dengan alasannya dan Open Settings membuka Pengaturan", async () => {
  const s = base();
  s.me.listening = false;
  s.pairing = { open_until: null, attempts_left: 0, closed_reason: null };
  const shown = [];
  const m = await open(s, { show: (p) => shown.push(p) });
  const win = q(m, '[data-section="pairing-window"]');
  const allow = win.querySelector('[data-action="pairing-open"]');
  const note = win.querySelector('[data-field="listening-off"]');
  assert.ok(allow.hasAttribute("disabled"));
  assert.match(note.textContent, /Incoming connections are off/);
  assert.equal(allow.getAttribute("aria-describedby"), note.getAttribute("id"));
  allow.click();
  await tick();
  assert.equal(cmds(m, "pairing_open").length, 0);
  win.querySelector('[data-action="settings"]').click();
  assert.deepEqual(shown, ["settings"]);
  // Koneksi masuk dinyalakan lagi: tombol aktif, tanpa jalan pintas dan tanpa rujukan ke catatan yang hilang.
  m.panel.update({ ...s, me: { ...s.me, listening: true } });
  const again = win.querySelector('[data-action="pairing-open"]');
  assert.equal(again.hasAttribute("disabled"), false);
  assert.ok(!again.getAttribute("aria-describedby"));
  assert.ok(!win.querySelector('[data-action="settings"]'));
  assert.ok(!win.querySelector('[data-field="listening-off"]'));
  m.panel.unmount();
});

test("Devices shows only the reported receiver and leaves session recovery to the shell", async () => {
  const s = localState();
  const m = await open(s, { os: "macos" });
  const focus = id => q(m, `[data-peer="${id}"] [data-field="focus"]`);
  assert.ok(!focus(P3));
  m.panel.update({ ...s, pointer_on: s.me.id });
  assert.ok(!focus(P3));
  m.panel.update({ ...s, pointer_on: P3, focus: { mode: "remote", peer: P3 } });
  assert.equal(focus(P3).textContent, "Pointer here");
  assert.ok(!q(m, '[data-action="focus"]'));
  m.panel.update({ ...s, focus: { mode: "remote", peer: P3 } });
  assert.equal(focus(P3).textContent, "Receiving input");
  m.panel.update({ ...s, focus: base().focus });
  assert.equal(focus(P3).textContent, "Broadcast · Mouse & keyboard");
  assert.ok(!focus(P2), "disconnected device does not receive a broadcast");
  assert.ok(!q(m, '[data-action="focus-local"]'));
  assert.equal(cmds(m, "focus_set").length, 0);
  m.panel.unmount();
});

test("pointer bersama tanpa peran pengendali: petunjuk tidak menyebut mouse belum bisa lintas perangkat", async () => {
  const s = localState();
  s.me.controller = false;
  s.settings.shared_pointer = true;
  const m = await open(s, { os: "macos" });
  const note = q(m, '[data-role="pointer-note"]');
  assert.match(note.textContent, /Connect a compatible device/);
  s.peers[0].caps.push("shared_pointer");
  s.peers[0].their_perms.control = true;
  s.backends = { session:"macos", caps:["control_target"] };
  m.panel.update(s);
  assert.doesNotMatch(note.textContent, /Move a mouse/);
  s.os_permissions.accessibility = s.os_permissions.listen_events = "granted";
  s.backends.caps.push("shared_pointer");
  m.panel.update(s);
  assert.match(note.textContent, /Move a mouse.*starting screen/);
  m.panel.update({ ...s, pointer_on: s.peers[0].id });
  assert.ok(note.hidden, "shell announces the receiver once");
  const linux = await open(s, { os: "linux" });
  assert.match(linux.root.querySelector('[data-hint="controller"]').textContent, /to use your mouse and keyboard on another device/);
  m.panel.unmount(); linux.panel.unmount();
});

test("pairing replacement retains focus and restores its original trigger on timeout", async () => {
  await withDom(async (focused) => {
    const m = await open();
    const trigger = q(m, '[data-action="disconnect"]');
    m.doc.activeElement = trigger;
    m.ipc.emit(PAIRING, prompt());
    m.ipc.emit(PAIRING, prompt({attempt: 4}));
    const replacement = q(m, '[role="dialog"]');
    m.ipc.emit(PAIRING, {type: "pairing_result", attempt: 3, ok: false, why: "expired"});
    assert.ok(focused.at(-1) === replacement);
    m.ipc.emit(PAIRING, {type: "pairing_result", attempt: 4, ok: false, why: "expired"});
    assert.ok(focused.at(-1) === trigger);
    m.panel.unmount();
  });
});

test("Devices labels remote control for the exact target and route while retaining runtime hints", async () => {
  const s = base();
  const p = s.peers[0];
  p.pending_pair = true;
  s.support = [{os: p.os, role: "target", feature: "inject", route: p.route.kind, status: "pending-validation"}];
  const m = await open(s);
  const label = () => q(m, `[data-peer="${p.id}"] [data-field="control-support"]`);
  assert.match(label().textContent, /Unverified on physical devices/);
  assert.ok(q(m, `[data-peer="${p.id}"] [data-state="pending"]`));
  s.support[0].status = "passed";
  m.panel.update(s);
  assert.ok(label() === null);
  p.route.kind = "tailscale";
  m.panel.update(s);
  assert.match(label().textContent, /Unverified/);
  m.panel.unmount();
});

test("success, decline and Escape return keyboard focus after pairing", async () => {
  await withDom(async (focused) => {
    for (const reason of ["success", "decline", "Escape"]) {
      const m = await open();
      const trigger = q(m, '[data-action="disconnect"]');
      m.doc.activeElement = trigger;
      m.ipc.emit(PAIRING, prompt());
      m.doc.activeElement = q(m, '[role="dialog"]');
      if (reason === "success") m.ipc.emit(PAIRING, {type: "pairing_result", attempt: 3, ok: true});
      if (reason === "decline") q(m, '[data-action="pair-reject"]').click();
      if (reason === "Escape") m.doc.dispatch("keydown", {key: "Escape"});
      assert.ok(focused.at(-1) === trigger, reason);
      m.panel.unmount();
    }
  });
});

test("Add device exposes discovery without accepting connections and can be addressed repeatedly", () => withDom(async (focused) => {
  const s = localState();
  s.pairing = {};
  const shown = [];
  const m = await open(s, { os: "macos", show: (...args) => shown.push(args) });
  const add = q(m, '[data-action="add-device"]');
  const area = q(m, '[id="dev-add"]');
  assert.ok(area.hidden);
  add.click();
  assert.ok(!area.hidden && focused.at(-1) === q(m, '[data-candidate="0"] [data-action="pair"]'));
  assert.equal(add.getAttribute("aria-expanded"), "true");
  assert.ok(m.panel.showAddDevice() === focused.at(-1) && !area.hidden);
  assert.equal(cmds(m, "pairing_open").length + cmds(m, "pair_with").length, 0);
  s.candidates = [];
  s.os_permissions.local_network = "denied";
  m.panel.update(s);
  assert.ok(m.panel.showAddDevice() === q(m, '[id="dev-h-cand"]'));
  q(m, '[data-action="connect-address"]').click();
  q(m, '[data-action="network-permission"]').click();
  q(m, '[data-action="network"]').click();
  assert.deepEqual(shown, [["connect", { manual: true }], ["onboarding"], ["connect"]]);
  add.click();
  assert.ok(area.hidden && focused.at(-1) === add);
  m.panel.unmount();
}));

test("Devices resolves peer and both clipboard permission shortcuts by stable identity", async () => {
  const s = localState();
  s.peers[1].name = s.peers[0].name;
  const m = await open(s);
  const a = q(m, `[data-peer="${P3}"]`), b = q(m, `[data-peer="${P2}"]`);
  assert.ok(m.panel.showDevice(P2) === b.querySelector('[data-action="connect"]'));
  assert.ok(!b.querySelector("details").hasAttribute("open") && !a.querySelector("details").hasAttribute("open"));
  for (const direction of ["read", "write"]) {
    assert.ok(m.panel.showClipboardPermission(P2, direction) === b.querySelector(`[data-perm="clip_${direction}"]`));
    assert.ok(b.querySelector("details").hasAttribute("open") && !a.querySelector("details").hasAttribute("open"));
  }
  assert.ok(m.panel.showDevice(P3) === a.querySelector("summary"));
  assert.ok(a.querySelector("details").hasAttribute("open"));
  assert.ok(m.panel.showDevice("removed") === q(m, '[id="dev-h-peers"]'));
  assert.equal(cmds(m, "peer_set_perms").length + cmds(m, "focus_set").length, 0);
  m.panel.unmount();
});

test("Devices delegates control once, uses the unique label, and blocks competing requests", async () => {
  const s = controlReadyState();
  s.peers[1].name = s.peers[0].name;
  s.peers[0].their_perms.control = true;
  let pending = false;
  const calls = [];
  const m = await open(s, { controlPeer(id) { calls.push(id); pending = true; }, pendingControl: () => pending });
  const control = () => q(m, '[data-action="focus"]');
  assert.equal(control().textContent, "Control Office PC · ID 33333333");
  const old = control();
  old.click(); old.click();
  const changed = structuredClone(s);
  changed.peers[1].name = "Another computer";
  m.panel.update(changed);
  assert.equal(control().textContent, "Control Office PC");
  assert.equal(control().getAttribute("aria-disabled"), "true");
  control().click();
  assert.deepEqual(calls, [P3]);
  pending = false;
  m.panel.updateControl();
  old.click(); // a detached button cannot initiate another request
  assert.ok(!control().hasAttribute("aria-disabled"));
  assert.deepEqual(calls, [P3]);
  m.panel.update({ ...s, controlled_by: { peer: P3 } });
  assert.ok(!control());
  assert.equal(cmds(m, "focus_set").length, 0);
  m.panel.unmount();
});

for (const initiator of [true, false]) {
  test(`pairing choices combine, preserve direction and stay in sync with custom permissions (initiator=${initiator})`, async () => {
    const s = localState();
    s.me.controller = false;
    const none = { control: false, broadcast: false, clip_read: false, clip_write: false, files_send: false, files_receive: false };
    const m = await open(s, { os: "macos" });
    const e = prompt({ initiator });
    m.ipc.emit(PAIRING, e);
    const summary = () => q(m, '[id="dev-pair-summary"]').textContent;
    const pick = key => q(m, `[data-preset="${key}"]`).click();
    const expected = (selected, make = false) => {
      assert.deepEqual(flags(m, "data-dperm"), { ...none, ...selected, ...(initiator ? { make_controller: make } : {}) });
    };
    expected({});
    assert.match(summary(), /without granting access/);
    pick("control");
    expected({ control: !initiator }, initiator);
    assert.match(summary(), initiator ? /other paired devices/ : /Office PC to control this computer/);
    pick("shared");
    expected({ control: true });
    assert.match(summary(), /both computers/);
    pick("text");
    const text = initiator ? { clip_read: true } : { clip_write: true };
    expected({ control: true, ...text });
    assert.match(summary(), initiator ? /read this computer/ : /write to this computer/);
    pick("control");
    expected({ control: !initiator, ...text }, initiator);
    assert.equal(q(m, '[data-preset="shared"]').getAttribute("aria-pressed"), "false");
    pick("files");
    const files = initiator ? { files_send: true } : { files_receive: true };
    expected({ control: !initiator, ...text, ...files }, initiator);
    pick("text");
    expected({ control: !initiator, ...files }, initiator);
    pick("text");
    const custom = q(m, '[data-dperm="broadcast"]');
    custom.checked = true;
    custom.dispatch("change");
    assert.match(summary(), /broadcast mouse/);
    assert.match(summary(), /clipboard/);
    pick("files");
    expected({ control: !initiator, ...text, broadcast: true }, initiator);
    pick("none");
    expected({});
    pick("files");
    expected(initiator ? { files_send: true } : { files_receive: true });
    assert.match(summary(), initiator ? /send files to Office PC/ : /send files to this computer/);
    assert.doesNotMatch(summary(), /clipboard|control|broadcast/);
    m.ipc.emit(PAIRING, e); // repeated event for the same attempt preserves the choice
    assert.equal(q(m, '[data-preset="files"]').getAttribute("aria-pressed"), "true");
    assert.equal(cmds(m, "pairing_confirm").length, 0);
    q(m, '[data-action="pair-accept"]').click();
    pick("control");
    assert.deepEqual(cmds(m, "pairing_confirm").map(c => c.args), [{
      attempt: 3, accept: true, make_controller: false, perms: { ...none, [initiator ? "files_send" : "files_receive"]: true },
    }]);
    assert.ok(qa(m, "[data-preset]").every(button => button.disabled));
    assert.equal(cmds(m, "peer_set_perms").length, 0);
    m.panel.unmount();
  });
}

test("one request carries all three features even when this computer already controls devices", async () => {
  const s = localState();
  s.me.controller = true;
  s.peers = [];
  const m = await open(s, { os: "windows" });
  m.ipc.emit(PAIRING, prompt({ initiator: true, supports_requests: true }));
  for (const key of ["control", "files", "text"]) q(m, `[data-preset="${key}"]`).click();
  q(m, '[data-action="pair-accept"]').click();
  const { request, perms, make_controller } = cmds(m, "pairing_confirm")[0].args;
  assert.deepEqual(request, { control: true, clipboard: true, files: true, shared_pointer: false });
  assert.equal(make_controller, false);
  assert.deepEqual(perms, { control: false, broadcast: false, clip_read: true, clip_write: false, files_send: true, files_receive: false });
  m.panel.unmount();
});

test("review is bound to the current code, requires explicit consent and can be reduced", async () => {
  const s = localState();
  s.peers = [];
  const m = await open(s, { os: "windows" });
  const e = prompt({ supports_requests: true });
  const review = { type: "pairing_review", attempt: e.attempt, request: { control: true, clipboard: true, files: true, shared_pointer: false } };
  m.ipc.emit(PAIRING, e);
  m.ipc.emit(PAIRING, { ...review, attempt: 99 });
  const accept = () => q(m, '[data-action="pair-accept"]');
  assert.equal(accept().disabled, true);
  assert.match(q(m, '[id="dev-pair-summary"]').textContent, /up to 2 minutes to review/);
  accept().click();
  assert.equal(qa(m, "[data-preset]").length, 0);
  m.ipc.emit(PAIRING, review);
  assert.equal(q(m, '[data-field="code"]').textContent, e.code);
  assert.deepEqual(flags(m, "data-dperm"), { control: true, broadcast: false, clip_write: true, clip_read: false, files_send: false, files_receive: true });
  q(m, '[data-preset="text"]').click();
  m.ipc.emit(PAIRING, review);
  m.ipc.emit(PAIRING, e);
  assert.equal(cmds(m, "pairing_confirm").length, 0);
  assert.equal(cmds(m, "peer_set_perms").length, 0);
  assert.doesNotMatch(q(m, '[id="dev-pair-summary"]').textContent, /clipboard/);
  accept().click();
  assert.deepEqual(cmds(m, "pairing_confirm")[0].args, {
    attempt: e.attempt, accept: true, make_controller: false,
    perms: { control: true, broadcast: false, clip_read: false, clip_write: false, files_send: false, files_receive: true },
  });
  m.panel.unmount();
});

test("waiting can be declined, manual review stays empty and Linux never substitutes classic control", async () => {
  for (const request of [undefined, null, { control: false, shared_pointer: true, clipboard: false, files: false }]) {
    const m = await open(localState(), { os: "linux" });
    m.ipc.emit(PAIRING, prompt({ supports_requests: true }));
    if (request !== undefined) {
      m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request });
      assert.equal(q(m, '[data-preset="none"]').getAttribute("aria-pressed"), "true");
      assert.ok(!q(m, '[data-preset="shared"]'));
      assert.ok(!q(m, '[data-action="pair-accept"]').disabled);
    }
    q(m, '[data-action="pair-reject"]').click();
    const { accept, perms } = cmds(m, "pairing_confirm")[0].args;
    assert.equal(accept, false);
    assert.ok(Object.values(perms).every(v => !v));
    m.panel.unmount();
  }
});

test("Linux shared pointer warning stays accurate after an explicit control grant", async () => {
  const m = await open(localState(), { os: "linux" });
  m.ipc.emit(PAIRING, prompt({ supports_requests: true }));
  m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { shared_pointer: true } });
  const control = q(m, '[data-dperm="control"]');
  assert.equal(control.checked, false);
  control.checked = true;
  control.dispatch("change");
  const warning = q(m, '[role="dialog"] [role="alert"]').textContent;
  assert.equal(warning, "Shared pointer isn’t supported on this computer.");
  assert.match(q(m, '[id="dev-pair-summary"]').textContent, /Allow Office PC to control this computer/);
  q(m, '[data-action="pair-accept"]').click();
  assert.equal(cmds(m, "pairing_confirm")[0].args.perms.control, true);
  m.panel.unmount();
});

test("when only the receiver remembers the peer, it compares the request without overwriting grants", async () => {
  const s = localState();
  const saved = s.peers[0].my_perms;
  Object.assign(saved, { control: true, broadcast: true, files_receive: false });
  const m = await open(s);
  m.ipc.emit(PAIRING, prompt({ fingerprint: P3, supports_requests: true }));
  const accept = () => q(m, '[data-action="pair-accept"]');
  assert.ok(accept().disabled);
  accept().click();
  m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { files: true } });
  const comparison = key => q(m, `[data-field="${key}"]`).textContent;
  assert.equal(comparison("requested"), "Receive files");
  assert.match(comparison("saved"), /Mouse & keyboard.*Receive broadcasts/);
  assert.doesNotMatch(comparison("saved"), /Receive files/);
  assert.deepEqual(flags(m, "data-dperm"), saved);
  q(m, '[data-preset="none"]').click();
  q(m, '[data-preset="files"]').click();
  m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { control: true } });
  assert.equal(comparison("requested"), "Receive files");
  assert.match(comparison("saved"), /Mouse & keyboard/);
  assert.equal(cmds(m, "pairing_confirm").length, 0);
  accept().click();
  const sent = cmds(m, "pairing_confirm")[0].args;
  assert.deepEqual(Object.keys(sent.perms).filter(key => sent.perms[key]), ["files_receive"]);
  assert.equal(cmds(m, "peer_set_perms").length, 0);
  m.panel.unmount();
});

test("a repeat initiator sends selected features without forwarding reverse grants or broadcast", async () => {
  const s = localState();
  Object.assign(s.peers[0].my_perms, {
    control: true, broadcast: true, clip_read: false, clip_write: true, files_send: false, files_receive: true,
  });
  const m = await open(s);
  m.ipc.emit(PAIRING, prompt({ fingerprint: P3, supports_requests: true, initiator: true }));
  q(m, '[data-preset="files"]').click();
  q(m, '[data-action="pair-accept"]').click();
  const { request, perms } = cmds(m, "pairing_confirm")[0].args;
  assert.deepEqual(request, { control: false, clipboard: false, files: true, shared_pointer: false });
  assert.deepEqual(perms, { ...s.peers[0].my_perms, files_send: true });
  m.panel.unmount();
});

test("a Pair only request and a manual confirmation preserve saved access until the user decides", async () => {
  for (const request of [{}, null]) {
    const s = localState();
    const m = await open(s);
    m.ipc.emit(PAIRING, prompt({ fingerprint: P3, supports_requests: true }));
    m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request });
    assert.deepEqual(flags(m, "data-dperm"), s.peers[0].my_perms);
    const requested = q(m, '[data-field="requested"]')?.textContent;
    assert.equal(requested, request ? "Pair only" : undefined);
    assert.equal(cmds(m, "pairing_confirm").length, 0);
    q(m, '[data-action="pair-reject"]').click();
    assert.equal(cmds(m, "pairing_confirm")[0].args.accept, false);
    m.panel.unmount();
  }
});

test("a saved control grant keeps the shared pointer guidance on repeat pairing", async () => {
  const s = localState();
  s.peers[0].my_perms.control = true;
  const m = await open(s, { os: "windows" });
  m.ipc.emit(PAIRING, prompt({ fingerprint: P3, supports_requests: true }));
  m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { shared_pointer: true } });
  assert.equal(q(m, '[data-field="requested"]').textContent, "Shared pointer");
  assert.equal(q(m, '[data-preset="shared"]').getAttribute("aria-pressed"), "true");
  assert.deepEqual(flags(m, "data-dperm"), s.peers[0].my_perms);
  m.panel.unmount();
});

test("the first snapshot resolves saved permissions even when review arrives before it", async () => {
  for (const known of [true, false]) {
    for (const early of [true, false]) {
      const s = localState();
      if (!known) s.peers = [];
      const m = await open(s);
      m.panel.update(null);
      const review = { type: "pairing_review", attempt: 3, request: { files: true } };
      m.ipc.emit(PAIRING, prompt({ fingerprint: P3, supports_requests: true }));
      if (early) m.ipc.emit(PAIRING, review);
      assert.equal(q(m, '[data-action="pair-accept"]').disabled, true);
      m.panel.update(s);
      if (!early) m.ipc.emit(PAIRING, review);
      const actual = flags(m, "data-dperm");
      if (known) {
        assert.deepEqual(actual, s.peers[0].my_perms);
        assert.equal(q(m, '[data-field="requested"]').textContent, "Receive files");
        assert.match(q(m, '[id="dev-pair-summary"]').textContent, /replaces this device/);
      } else {
        assert.deepEqual(Object.keys(actual).filter(k => actual[k]), ["files_receive"]);
      }
      assert.equal(cmds(m, "pairing_confirm").length, 0);
      m.panel.unmount();
    }
  }
});

test("partial approval reports unavailable features alongside the actual next step", async () => {
  const s = localState();
  const m = await open(s, { os: "windows" });
  m.ipc.emit(PAIRING, prompt({ initiator: true, supports_requests: true }));
  for (const key of ["shared", "text", "files"]) q(m, `[data-preset="${key}"]`).click();
  q(m, '[data-action="pair-accept"]').click();
  s.settings.shared_pointer = false;
  const peer = s.peers[0];
  peer.my_perms = cmds(m, "pairing_confirm")[0].args.perms;
  peer.their_perms = { control: false, clip_write: false, files_receive: true };
  peer.caps = ["file_receive"];
  m.panel.update(s);
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: true, peer: P3 });
  const message = () => q(m, '[data-section="after-pairing"] p').textContent;
  assert.match(message(), /hasn’t allowed mouse and keyboard control.*hasn’t allowed clipboard text/);
  assert.doesNotMatch(message(), /file offers|Turn on|unavailable/);
  assert.ok(!q(m, '[data-action="next-settings"]'));
  peer.os = "linux";
  m.panel.update(s);
  assert.match(message(), /isn’t supported on Linux.*hasn’t allowed clipboard text/);
  assert.ok(q(m, '[data-action="next-permissions"]'));
  assert.ok(!q(m, '[data-action="next-settings"]'));
  peer.os = "windows";
  peer.caps.push("shared_pointer");
  m.panel.update(s);
  assert.match(message(), /hasn’t allowed mouse and keyboard control/);
  peer.their_perms.control = peer.their_perms.clip_write = true;
  m.panel.update(s);
  assert.match(message(), /Turn on “Share one pointer.*on this computer/);
  assert.doesNotMatch(message(), /hasn’t allowed/);
  m.panel.unmount();
});

test("shared pointer guides both new computers to Settings, then identifies which one still needs setup", async () => {
  for (const initiator of [true, false]) {
    const s = localState();
    s.me.controller = false;
    s.settings.shared_pointer = false;
    s.os_permissions.accessibility = "granted";
    const shown = [];
    const m = await open({ ...s, peers: [] }, {
      os: initiator ? "windows" : "macos", show: (...args) => shown.push(args),
    });
    m.ipc.emit(PAIRING, prompt({ initiator, fingerprint: P3, supports_requests: true }));
    if (initiator) q(m, '[data-preset="shared"]').click();
    else m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { shared_pointer: true } });
    q(m, '[data-action="pair-accept"]').click();
    const peer = s.peers[0];
    peer.my_perms = cmds(m, "pairing_confirm")[0].args.perms;
    peer.their_perms.control = true;
    assert.equal(peer.my_perms.control, true);
    m.panel.update(s);
    m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: true, peer: P3 });
    const next = q(m, '[data-section="after-pairing"]');
    const message = () => next.querySelector("p").textContent;
    assert.match(message(), /Turn on “Share one pointer across devices” in Settings on both computers/);
    assert.ok(q(m, '[data-hint="controller"]').closest("[hidden]"));
    assert.ok(!next.querySelector('[data-action="next-permissions"]'));
    next.querySelector('[data-action="next-settings"]').click();
    assert.deepEqual(shown, [["settings", { sharedPointer: true }]]);
    s.settings.shared_pointer = true;
    m.panel.update(s);
    assert.match(message(), /On Office PC, check.*Settings.*input permissions/);
    assert.ok(!next.querySelector('[data-action="next-settings"]'));
    peer.caps.push("shared_pointer");
    m.panel.update(s);
    assert.match(message(), /Move a mouse/);
    s.pointer_on = s.me.id;
    m.panel.update(s);
    assert.match(message(), /right edge/);
    assert.ok(next.querySelector('[data-action="trial-done"]'));
    s.pointer_on = P3;
    m.panel.update(s);
    assert.match(message(), /Office PC.*left edge.*return/i);
    assert.doesNotMatch(message(), /right edge/);
    m.panel.update({ ...s, layout: { ...s.layout, routes: s.layout.routes.slice(0, 1) } });
    assert.match(message(), /Bring pointer here/);
    m.panel.update({ ...s, pointer_on: P2 });
    assert.match(message(), /Bring pointer here/);
    assert.doesNotMatch(message(), /right edge|left edge/);
    m.panel.update({ ...s, session_blocked: true });
    assert.match(message(), /paused/);
    assert.equal(cmds(m, "focus_set").length, 0);
    peer.my_perms = { ...peer.my_perms, control: false };
    m.panel.update(s);
    assert.match(message(), /control in both directions/);
    assert.ok(next.querySelector('[data-action="next-permissions"]'));
    assert.ok(!next.querySelector('[data-action="trial-done"]'));
    next.querySelector('[data-action="finish"]').click();
    assert.ok(!q(m, '[data-hint="controller"]').closest("[hidden]"));
    m.panel.unmount();
  }
});

test("pairing again waits for a pending revocation to reach the saved snapshot", async () => {
  const s = localState();
  const m = await open(s);
  let complete;
  await remount(m, s, { peer_set_perms: () => new Promise(resolve => { complete = resolve; }) });
  const input = q(m, `[data-peer="${P3}"] [data-perm="control"]`);
  input.checked = false;
  input.dispatch("change");
  m.ipc.emit(PAIRING, prompt({ fingerprint: P3, supports_requests: true }));
  m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { control: true } });
  complete();
  await tick();
  assert.equal(q(m, '[data-action="pair-accept"]').disabled, true);
  s.peers[0].my_perms = cmds(m, "peer_set_perms")[0].args.perms;
  m.panel.update(s);
  assert.equal(flags(m, "data-dperm").control, false);
  assert.ok(!q(m, '[data-action="pair-accept"]').disabled);
  m.panel.unmount();
});

test("restoring an incoming shared pointer grant keeps its mode and never adds other shortcuts", async () => {
  const m = await open(localState(), { os: "windows" });
  m.ipc.emit(PAIRING, prompt({ supports_requests: true }));
  m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { shared_pointer: true } });
  assert.ok(!q(m, '[data-preset="control"]'));
  const control = q(m, '[data-dperm="control"]');
  for (const checked of [false, true]) {
    control.checked = checked;
    control.dispatch("change");
    assert.equal(q(m, '[data-preset="shared"]').getAttribute("aria-pressed"), String(checked));
  }
  assert.match(q(m, '[id="dev-pair-summary"]').textContent, /shared pointer/);
  m.panel.unmount();
});

test("a known fingerprint preserves prior grants, never a name or short device code", async () => {
  const s = localState();
  const m = await open(s, { os: "linux" });
  m.ipc.emit(PAIRING, prompt({ fingerprint: P3 }));
  assert.deepEqual(flags(m, "data-dperm"), s.peers[0].my_perms);
  assert.match(q(m, '[id="dev-pair-summary"]').textContent, /replaces this device/);
  assert.ok(!q(m, '[data-preset="shared"]'));
  m.ipc.emit(PAIRING, prompt({ attempt: 4, fingerprint: P3.slice(0, 8) }));
  assert.ok(Object.values(flags(m, "data-dperm")).every(v => !v));
  m.panel.unmount();
});

test("Files only waits for the matching peer after confirmation and opens Sharing without input setup", async () => {
  const s = localState();
  s.peers = [];
  const shown = [];
  const m = await open(s, { os: "macos", show: panel => shown.push(panel) });
  m.ipc.emit(PAIRING, prompt({ initiator: true }));
  q(m, '[data-preset="files"]').click();
  q(m, '[data-action="pair-accept"]').click();
  q(m, '[data-action="pair-close"]').click();
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 4, ok: true, peer: P2 });
  const next = q(m, '[data-section="after-pairing"]');
  assert.ok(next.hidden);
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: true, peer: P3 });
  assert.match(next.querySelector("p").textContent, /Waiting/);
  m.panel.update({ ...s, peers: [{ ...base().peers[0], id: P2 }] });
  assert.ok(!next.querySelector('[data-action="next-transfer"]'));
  const paired = localState();
  paired.peers[0].my_perms = cmds(m, "pairing_confirm")[0].args.perms;
  m.panel.update(paired);
  assert.ok(!next.querySelector('[data-action="next-onboarding"]'));
  assert.ok(q(m, '[data-role="macos-perm-banner"]').hidden);
  next.querySelector('[data-action="next-transfer"]').click();
  assert.deepEqual(shown, ["transfer"]);
  next.querySelector('[data-action="finish"]').click();
  assert.ok(next.hidden);
  assert.ok(!q(m, '[data-role="macos-perm-banner"]').hidden);
  assert.equal(cmds(m, "focus_set").length, 0);
  m.panel.unmount();
});

test("post-pair guidance follows confirmed permission edits in both directions", async () => {
  const s = localState();
  const m = await open(s, { os: "windows" });
  m.ipc.emit(PAIRING, prompt({ fingerprint: P3 }));
  q(m, '[data-preset="none"]').click();
  q(m, '[data-action="pair-accept"]').click();
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: true, peer: P3 });
  const next = q(m, '[data-section="after-pairing"]');
  const message = () => next.querySelector("p").textContent;
  assert.match(message(), /Checking permissions/, "the old session still grants control");
  m.panel.update({ ...s, clipboard: { paused: true } });
  assert.match(message(), /Checking permissions/, "an unrelated update still carries the previous permissions");
  s.peers[0].my_perms = cmds(m, "pairing_confirm")[0].args.perms;
  m.panel.update({ ...s, controlled_by: { peer: P3, broadcast: false } });
  assert.match(message(), /Waiting for the previous control session/);
  m.panel.update(s);
  assert.match(message(), /No access granted/);
  next.querySelector('[data-action="next-permissions"]').click();
  for (const [key, checked, status] of [
    ["control", true, /try controlling this computer/],
    ["control", false, /No access granted/],
    ["files_receive", true, /Review the destination/],
    ["files_receive", false, /No access granted/],
  ]) {
    const input = q(m, `[data-peer="${P3}"] [data-perm="${key}"]`);
    input.checked = checked;
    input.dispatch("change");
    assert.match(message(), /Checking permissions/);
    m.panel.update(s);
    assert.match(message(), /Checking permissions/, "unrelated state cannot confirm an edit");
    s.peers[0].my_perms = cmds(m, "peer_set_perms").at(-1).args.perms;
    m.panel.update(s);
    assert.match(message(), status);
  }
  m.panel.update({ ...s, peers: s.peers.filter(p => p.id !== P3) });
  assert.ok(next.hidden, "a forgotten peer must not leave a waiting card");
  m.panel.unmount();
});

test("a Mac receiving control needs Accessibility but can leave Input Monitoring off", async () => {
  const s = localState();
  s.me.controller = false;
  s.os_permissions = { accessibility: "granted", post_events: "granted", listen_events: "denied" };
  const shown = [];
  const m = await open({ ...s, peers: [] }, { os: "macos", show: (...args) => shown.push(args) });
  m.ipc.emit(PAIRING, prompt({ fingerprint: P3, supports_requests: true }));
  m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { control: true } });
  q(m, '[data-action="pair-accept"]').click();
  s.peers[0].my_perms = cmds(m, "pairing_confirm")[0].args.perms;
  m.panel.update(s);
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: true, peer: P3 });
  const next = q(m, '[data-section="after-pairing"]');
  assert.match(next.querySelector("p").textContent, /try controlling this computer/);
  assert.ok(!next.querySelector('[data-action="next-onboarding"]'));
  assert.ok(q(m, '[data-role="macos-perm-banner"]').hidden);
  for (const key of ["accessibility", "post_events"]) {
    m.panel.update({ ...s, os_permissions: { ...s.os_permissions, [key]: "not_determined" } });
    assert.match(next.querySelector("p").textContent, /Accessibility/);
    assert.doesNotMatch(next.querySelector("p").textContent, /Input Monitoring/);
    next.querySelector('[data-action="next-onboarding"]').click();
    assert.deepEqual(shown.pop(), ["onboarding", { inputRoles: { source: false, target: true } }]);
  }
  m.panel.update(s);
  next.querySelector('[data-action="finish"]').click();
  assert.ok(q(m, '[data-role="macos-perm-banner"]').hidden);
  m.panel.update({ ...s, me: { ...s.me, controller: true } });
  assert.ok(!q(m, '[data-role="macos-perm-banner"]').hidden);
  m.panel.unmount();
});

test("a late permission or forget reply cannot hide the reason pairing stopped", async () => {
  for (const forget of [true, false]) {
    const s = localState();
    const m = await open(s);
    m.ipc.emit(PAIRING, prompt({ fingerprint: P3, supports_requests: true, initiator: true }));
    q(m, '[data-action="pair-accept"]').click();
    q(m, '[data-action="pair-close"]').click();
    await tick();
    const row = () => q(m, `[data-peer="${P3}"]`);
    if (forget) {
      row().querySelector('[data-action="forget"]').click();
      row().querySelector('[data-action="forget-confirm"]').click();
    } else {
      const box = row().querySelector('[data-perm="control"]');
      box.checked = false;
      box.dispatch("change");
    }
    m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: false, why: "access_changed" });
    await tick();
    assert.match(q(m, '[role="status"]').textContent, /Pairing stopped.*access/);
    assert.ok(q(m, '[data-section="after-pairing"]').hidden);
    m.panel.unmount();
  }
});

test("revoking a grant from the mouse and keyboard preset ends the incoming trial", async () => {
  const s = localState();
  const m = await open(s, { os: "windows" });
  m.ipc.emit(PAIRING, prompt({ fingerprint: P3, initiator: false }));
  q(m, '[data-preset="none"]').click();
  q(m, '[data-preset="control"]').click();
  q(m, '[data-action="pair-accept"]').click();
  s.peers[0].my_perms = cmds(m, "pairing_confirm")[0].args.perms;
  m.panel.update(s);
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: true, peer: P3 });
  const message = () => q(m, '[data-section="after-pairing"] p').textContent;
  assert.match(message(), /try controlling this computer/);
  s.peers[0].my_perms = { ...s.peers[0].my_perms, control: false };
  m.panel.update(s);
  assert.match(message(), /No access granted/);
  m.panel.unmount();
});

test("an independent broadcast choice explains the control prerequisite without enabling it", async () => {
  const s = localState();
  s.me.controller = false;
  const m = await open({ ...s, peers: [] }, { os: "macos" });
  m.ipc.emit(PAIRING, prompt({ fingerprint: P3 }));
  const broadcast = q(m, '[data-dperm="broadcast"]');
  broadcast.checked = true;
  broadcast.dispatch("change");
  assert.match(q(m, '[id="dev-pair-summary"]').textContent, /Broadcast also needs/i);
  q(m, '[data-action="pair-accept"]').click();
  const saved = cmds(m, "pairing_confirm")[0].args.perms;
  assert.ok(saved.broadcast && !saved.control);
  s.peers = [{ ...s.peers[0], my_perms: saved }];
  m.panel.update(s);
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: true, peer: P3 });
  const next = q(m, '[data-section="after-pairing"]');
  assert.match(next.querySelector("p").textContent, /Broadcast also needs/);
  assert.ok(next.querySelector('[data-action="next-permissions"]'));
  assert.ok(!next.querySelector('[data-action="next-onboarding"]'));
  m.panel.unmount();
});

test("a first control trial requires a real route and never generates input", async () => {
  const s = localState();
  s.peers[0].their_perms.control = true;
  const shown = [];
  const m = await open(s, { os: "macos", show: (panel, opts) => shown.push(opts ? [panel, opts.device ?? opts.inputRoles] : panel) });
  m.ipc.emit(PAIRING, prompt({ initiator: true }));
  q(m, '[data-preset="control"]').click();
  q(m, '[data-action="pair-accept"]').click();
  s.peers[0].my_perms = cmds(m, "pairing_confirm")[0].args.perms;
  m.panel.update(s);
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: true, peer: P3 });
  const next = q(m, '[data-section="after-pairing"]');
  next.querySelector('[data-action="next-onboarding"]').click();
  assert.deepEqual(shown.pop(), ["onboarding", { source: true, target: false }]);
  s.os_permissions.accessibility = "granted";
  m.panel.update({ ...s, layout: { ...s.layout, routes: [] } });
  assert.ok(!next.querySelector('[data-action="next-help"]'));
  assert.ok(!next.querySelector('[data-crossing]'));
  m.panel.update(s);
  assert.match(next.querySelector("p").textContent, /Return using the menu bar.*right edge.*and back/);
  const trial = next.querySelector('[data-crossing="right"]');
  assert.equal(trial.getAttribute("aria-hidden"), "true");
  assert.deepEqual(trial.children.map(x => x.textContent), ["1", "2"]);
  assert.equal(trial.querySelector('[data-segment="right"]').style.height, 1080 / 1117 * 100 + "%");
  assert.doesNotMatch(next.querySelector("p").textContent, /%/);
  assert.ok(!q(m, '[aria-describedby="dev-return-shortcut"]') || q(m, '[id="dev-return-shortcut"]'));
  for (const [focus, expected] of [
    [{ mode: "remote", peer: P3 }, /Office PC.*left edge.*return/],
    [{ mode: "remote", peer: P2 }, /Return to this computer/],
    [{ mode: "broadcast" }, /Stop Broadcast/],
  ]) {
    m.panel.update({ ...s, focus });
    assert.match(next.querySelector("p").textContent, expected);
    assert.doesNotMatch(next.querySelector("p").textContent, /right edge/);
    if (focus.peer === P3) {
      assert.deepEqual(next.querySelector('[data-crossing="left"]').children.map(x => x.textContent), ["2", "1"]);
    } else assert.ok(!next.querySelector("[data-crossing]"));
  }
  m.panel.update({ ...s, controlled_by: { peer: P2 } });
  assert.match(next.querySelector("p").textContent, /Take back control/);
  m.panel.update(s);
  next.querySelector('[data-action="next-position"]').click();
  assert.deepEqual(shown.pop(), ["layout", P3]);
  assert.equal(cmds(m, "layout_apply").length, 0);
  next.querySelector('[data-action="next-help"]').click();
  assert.match(next.querySelector("p").textContent, /Release all keys/);
  next.querySelector('[data-action="next-retry"]').click();
  assert.ok(next.querySelector('[data-action="trial-done"]'));
  next.querySelector('[data-action="next-help"]').click();
  next.querySelector('[data-action="next-layout"]').click();
  assert.deepEqual(shown, ["layout"]);
  assert.equal(cmds(m, "focus_set").length, 0);
  m.panel.unmount();
});

test("first pairing offers classic control first and labels shared pointer as an optional replacement", async t => {
  const s = localState();
  s.peers = [];
  s.me.controller = false;
  const m = await open(s, { os: "windows" });
  t.after(() => m.panel.unmount());
  m.ipc.emit(PAIRING, prompt({ initiator: true, supports_requests: true }));
  assert.equal(q(m, "[data-preset]").getAttribute("data-preset"), "control");
  const shared = q(m, '[data-preset="shared"]');
  const classic = q(m, '[data-preset="control"]');
  const alternate = shared.closest("details");
  assert.ok(alternate && !alternate.hasAttribute("open"));
  assert.match(alternate.querySelector("summary").textContent, /Experimental/);
  assert.equal(classic.getAttribute("aria-pressed"), "false");
  assert.equal(shared.getAttribute("aria-pressed"), "false");
  assert.ok(!Object.values(flags(m, "data-dperm")).some(Boolean));
  classic.click();
  q(m, '[data-preset="files"]').click();
  alternate.setAttribute("open", "");
  shared.click();
  assert.equal(classic.getAttribute("aria-pressed"), "false");
  assert.match(alternate.querySelector("summary").textContent, /selected/);
  classic.click();
  assert.equal(shared.getAttribute("aria-pressed"), "false");
  assert.equal(flags(m, "data-dperm").control, false);
  assert.ok(flags(m, "data-dperm").files_send);
  assert.equal(cmds(m, "pairing_confirm").length, 0);
});

test("file options apply to one peer and report the current screen edge", async () => {
  const s = localState();
  s.layout.routes = [{ from: ["self", "src"], to: [P3, "dst"], side: "right" }];
  s.peers[0].my_perms.files_send = true;
  s.peers[0].my_perms.files_receive = true;
  s.peers[0].their_perms.files_receive = true;
  const m = await open(s, { os: "windows" });
  const row = () => q(m, `[data-peer="${P3}"]`);
  const option = key => row().querySelector(`[data-option="${key}"]`);
  const hint = () => row().querySelector('[data-field="edge-hint"]').textContent;
  assert.match(hint(), /off.*right edge/i);
  assert.doesNotMatch(hint(), /send immediately/);
  const enable = key => {
    const input = option(key);
    assert.equal(input.checked, false);
    input.checked = true;
    input.dispatch("change");
  };
  enable("edge_send");
  assert.match(hint(), /right edge.*before you release/);
  enable("accept_direct");
  await tick();
  assert.deepEqual(cmds(m, "peer_set_options").map(c => c.args), [
    { peer: P3, files: { edge_send: true, cross_screen: false, allow_drop: false, accept_direct: false } },
    { peer: P3, files: { edge_send: true, cross_screen: false, allow_drop: false, accept_direct: true } },
  ]);
  enable("cross_screen");
  assert.match(hint(), /compatible Tetituts/);
  assert.doesNotMatch(hint(), /before you release/);
  enable("allow_drop");
  await tick();
  assert.equal(option("edge_send").checked, false);
  assert.deepEqual(cmds(m, "peer_set_options").at(-1).args.files,
    { edge_send: false, cross_screen: true, allow_drop: true, accept_direct: true });
  enable("edge_send");
  await tick();
  assert.equal(option("cross_screen").checked, false);
  s.peers[0].options.files = { edge_send: true, allow_drop: true, accept_direct: true };
  s.layout.routes = [];
  m.panel.update(s);
  assert.ok(option("edge_send").checked);
  assert.match(row().querySelector('[data-field="edge-hint"]').textContent, /Place the displays/);
  m.panel.unmount();
  const other = await open(localState(), { os: "macos" });
  assert.equal(qa(other, '[data-option="edge_send"]').length, 0);
  assert.ok(qa(other, '[data-option="accept_direct"]').length);
  other.panel.unmount();
});

test("a coalesced permission revocation cannot revive a quick file option on the next edit", async () => {
  for (const receive of [true, false]) {
    const s = localState();
    const peer = s.peers[0];
    const m = await open(s, { os: "windows" });
    const direction = receive ? "files_receive" : "files_send";
    const option = key => q(m, `[data-peer="${P3}"] [data-option="${key}"]`);
    const change = async (input, checked) => {
      input.checked = checked;
      input.dispatch("change");
      await tick();
    };
    const stale = receive ? "accept_direct" : "edge_send";
    await change(option(stale), true);
    // The two commands are committed before the next 10 Hz state update.
    await change(q(m, `[data-peer="${P3}"] [data-perm="${direction}"]`), false);
    peer.my_perms[direction] = false;
    peer.options.files = {};
    m.panel.update(s);
    assert.ok(option(stale).disabled && !option(stale).checked);
    await change(q(m, `[data-peer="${P3}"] [data-perm="${direction}"]`), true);
    peer.my_perms[direction] = true;
    m.panel.update(s);
    assert.ok(!option(stale).disabled && !option(stale).checked);
    await change(option(receive ? "edge_send" : "allow_drop"), true);
    assert.equal(cmds(m, "peer_set_options").at(-1).args.files[stale], false);
    m.panel.unmount();
  }
});

test("an old saved opt-in cannot be copied between a fast revoke and re-grant before the next snapshot", async () => {
  const s = localState();
  s.peers[0].options.files = { accept_direct: true };
  const m = await open(s, { os: "windows" });
  const field = key => q(m, `[data-peer="${P3}"] [data-${key === "files_receive" ? "perm" : "option"}="${key}"]`);
  assert.ok(field("accept_direct").checked);
  for (const checked of [false, true]) {
    const input = field("files_receive");
    input.checked = checked;
    input.dispatch("change");
    await tick();
  }
  assert.equal(cmds(m, "peer_set_perms").length, 2);
  const edge = field("edge_send");
  edge.checked = true;
  edge.dispatch("change");
  await tick();
  assert.equal(cmds(m, "peer_set_options").at(-1).args.files.accept_direct, false);
  assert.ok(!field("accept_direct").checked);
  m.panel.unmount();
});

test("a quick option cannot submit an old grant while a file permission command is unresolved", async () => {
  for (const succeeds of [false, true]) {
    const s = localState();
    s.peers[0].options.files = { accept_direct: true };
    const m = await open(s, { os: "windows" });
    let settle;
    await remount(m, s, { ...NOOPS, peer_set_perms: () => new Promise((resolve, reject) => {
      settle = () => succeeds ? resolve() : reject(new Error("Storage unavailable"));
    }) });
    const input = key => q(m, `[data-peer="${P3}"] [data-${key === "files_receive" ? "perm" : "option"}="${key}"]`);
    const permission = input("files_receive");
    permission.checked = false;
    permission.dispatch("change");
    m.panel.update({ ...s, session_blocked: true });
    const edge = input("edge_send");
    assert.ok(edge.closest("fieldset").disabled);
    edge.checked = true;
    edge.dispatch("change");
    assert.equal(cmds(m, "peer_set_options").length, 0);
    settle();
    await tick();
    assert.ok(!input("edge_send").closest("fieldset").disabled);
    assert.equal(input("accept_direct").checked, !succeeds);
    m.panel.unmount();
  }
});

test("a failed option write cannot restore a previously saved opt-in across a revoke and re-grant", async () => {
  const s = localState();
  s.peers[0].options.files = { accept_direct: true };
  const m = await open(s, { os: "windows" });
  let reject;
  await remount(m, s, { ...NOOPS, peer_set_options: () => new Promise((_, fail) => { reject = fail; }) });
  const change = (key, checked) => {
    const field = key === "files_receive" ? "perm" : "option";
    const input = q(m, `[data-peer="${P3}"] [data-${field}="${key}"]`);
    input.checked = checked;
    input.dispatch("change");
  };
  change("edge_send", true);
  change("files_receive", false);
  await tick();
  change("files_receive", true);
  await tick();
  reject(new Error("Storage unavailable"));
  await tick();
  assert.ok(!q(m, `[data-peer="${P3}"] [data-option="accept_direct"]`).checked);
  assert.ok(!q(m, `[data-peer="${P3}"] [data-option="edge_send"]`).checked);
  m.panel.unmount();
});

for (const fail of [false, true]) test(`an in-flight option stays revoked when the queued edit ${fail ? "fails" : "succeeds"}`, async () => {
  const s = localState();
  const m = await open(s, { os: "windows" });
  let release;
  await remount(m, s, { ...NOOPS,
    peer_set_options: () => {
      if (!release) return new Promise(resolve => { release = resolve; });
      if (fail) throw new Error("Storage unavailable");
    },
  });
  const change = (key, value = true) => {
    const field = key === "files_receive" ? "perm" : "option";
    const el = q(m, `[data-peer="${P3}"] [data-${field}="${key}"]`);
    el.checked = value;
    el.dispatch("change");
  };
  change("accept_direct");
  change("edge_send");
  change("files_receive", false);
  await tick();
  assert.equal(cmds(m, "peer_set_options").length, 1);
  s.peers[0].my_perms.files_receive = false;
  m.panel.update(s);
  release();
  await tick();
  assert.equal(cmds(m, "peer_set_options").length, 2);
  assert.deepEqual(cmds(m, "peer_set_options").at(-1).args.files,
    { edge_send: true, cross_screen: false, allow_drop: false, accept_direct: false });
  if (!fail) s.peers[0].options.files = { edge_send: true };
  change("files_receive", true);
  await tick();
  s.peers[0].my_perms.files_receive = true;
  m.panel.update(s);
  assert.ok(!q(m, `[data-peer="${P3}"] [data-option="accept_direct"]`).checked);
  assert.equal(q(m, `[data-peer="${P3}"] [data-option="edge_send"]`).checked, !fail);
  m.panel.unmount();
});

test("Finder can send and receive cross-screen without enabling instant edge send", async () => {
  const s = localState(), p = s.peers[0];
  s.layout.routes = [{ from: ["self", "mac"], to: [P3, "win"], side: "left" }];
  s.os_permissions = { ...s.os_permissions, accessibility: "denied" };
  p.os = "windows";
  p.my_perms.files_send = p.my_perms.files_receive = p.their_perms.files_receive = true;
  p.caps = [...p.caps, "folder_drag"];
  const m = await open(s, { os: "macos" });
  const row = q(m, '[data-peer="' + P3 + '"]');
  const hint = () => row.querySelector('[data-field="edge-hint"]').textContent;
  assert.match(hint(), /off.*left edge/i);
  assert.doesNotMatch(hint(), /Drag from Finder/);
  assert.match(row.querySelector('[data-action="drag-permissions"]').textContent, /Review Mac permissions/);
  assert.ok(!row.querySelector('[data-option="edge_send"]'));
  for (const key of ["cross_screen", "allow_drop"]) {
    const input = row.querySelector('[data-option="' + key + '"]');
    assert.equal(input.checked, false);
    input.checked = true;
    input.dispatch("change");
  }
  await tick();
  assert.deepEqual(cmds(m,"peer_set_options").at(-1).args.files,
    { edge_send:false, cross_screen:true, allow_drop:true, accept_direct:false });
  assert.match(hint(), /Accessibility/);
  assert.doesNotMatch(hint(), /Drag from Finder/);
  s.os_permissions.accessibility = s.os_permissions.listen_events = "granted";
  p.options.files = {cross_screen:true, allow_drop:true};
  m.panel.update(s);
  assert.match(q(m, '[data-field="edge-hint"]').textContent, /Finder.*left edge.*Explorer/);
  m.panel.unmount();
});

test("Windows explains when the connected Mac needs a newer build", async () => {
  const s = localState(), p = s.peers[0];
  p.os = "macos";
  p.my_perms.files_send = p.their_perms.files_receive = true;
  p.options.files = {cross_screen:true};
  s.layout.routes = [{ from: ["self","windows"], to: [P3,"mac"], side: "right" }];
  const m = await open(s, { os:"windows" });
  const hint = () => q(m, '[data-peer="' + P3 + '"]').querySelector('[data-field="edge-hint"]').textContent;
  assert.match(hint(), /compatible Tetituts/);
  p.caps.push("folder_drag");
  m.panel.update(s);
  assert.match(hint(), /Explorer.*right edge.*Finder/);
  assert.match(hint(), /allow.*drops/i);
  assert.match(hint(), /Esc/);
  m.panel.unmount();
});
