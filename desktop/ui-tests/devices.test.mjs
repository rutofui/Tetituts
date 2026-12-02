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
const prompt = (o = {}) => ({ type: "pairing_prompt", attempt: 3, name: "PC Kantor", code: "482913", fingerprint: "ab12 cd34 ef56 7890 ab12 cd34 ef56 7890", initiator: false, ...o });
const flags = (m, attr) => Object.fromEntries(qa(m, `[${attr}]`).map((e) => [e.getAttribute(attr), e.checked]));

test("peer dan kandidat fixture dirender", async () => {
  const m = await open();
  const p3 = q(m, `[data-peer="${P3}"]`), p2 = q(m, `[data-peer="${P2}"]`);
  assert.equal(p3.querySelector('[data-field="name"]').textContent, "PC Kantor");
  assert.equal(p3.querySelector('[data-field="status"]').textContent, "Terhubung");
  assert.match(p3.querySelector('[data-field="route"]').textContent, /LAN.*cepat/);
  assert.equal(p2.querySelector('[data-field="status"]').textContent, "Terputus");
  assert.match(p2.querySelector('[data-field="last_error"]').textContent, /koneksi ditolak/);
  assert.match(p3.querySelector('[data-field="caps"]').textContent, /Dapat dikendalikan/);
  assert.match(p3.querySelector('[data-field="focus"]').textContent, /siaran/);
  assert.match(p2.querySelector('[data-field="controlling"]').textContent, /mengendalikan komputer ini/);
  assert.equal(qa(m, "[data-candidate]").length, 2);
  assert.equal(q(m, '[data-candidate="0"] [data-field="name"]').textContent, "Laptop Linux");
  assert.ok(q(m, '[data-candidate="0"] [data-field="paired"]') === null, "kandidat 0 tanpa lencana");
  assert.equal(q(m, '[data-candidate="1"] [data-field="paired"]').textContent, "Sudah dipasangkan");
});

test("pending_pair tampil", async () => {
  const s = base(); s.peers[0].pending_pair = true;
  const m = await open(s);
  assert.equal(q(m, `[data-peer="${P3}"] [data-field="pending"]`).textContent, "Menunggu konfirmasi pemasangan");
});

test("pintasan kembali yang terpasang tampil sebelum dan selama kendali", async () => {
  const s = base();
  s.focus = { mode: "local" };
  s.settings.chord = { ctrl: false, alt: true, shift: false, meta: true, key: "KeyQ" };
  const m = await open(s, { os: "macos" });
  const peers = q(m, '[data-section="peers"]');
  assert.match(peers.querySelector('[id="dev-return-shortcut"]').textContent, /Option \+ Cmd \+ Q/);
  assert.equal(q(m, `[data-peer="${P3}"] [data-action="focus"]`).getAttribute("aria-describedby"), "dev-return-shortcut");
  m.panel.update({ ...s, focus: { mode: "remote", peer: P3 } });
  assert.match(q(m, '[data-slot="back"]').querySelector('[id="dev-return-shortcut"]').textContent, /Option \+ Cmd \+ Q/);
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

test("pintasan dari daftar kosong membuka Koneksi dan Pengaturan", async () => {
  const targets = [];
  const s = base(); s.peers = []; s.candidates = []; s.me.controller = false;
  const m = await open(s, { show: (name) => targets.push(name) });
  q(m, '[data-action="connect-address"]').click();
  q(m, '[data-action="settings"]').click();
  assert.deepEqual(targets, ["connect", "settings"]);
});

test("pairing sukses: Cocok -> pairing_confirm K-5 -> result menutup dialog", async () => {
  const m = await open();
  m.ipc.emit(PAIRING, prompt());
  const dlg = q(m, '[role="dialog"]');
  assert.equal(dlg.getAttribute("aria-modal"), "true");
  assert.equal(q(m, '[data-slot="dialog"]').querySelectorAll('[class="dev-backdrop"]').length, 1); // n-N4: latar pemblokir klik
  assert.ok(dlg.getAttribute("aria-labelledby"));
  assert.equal(q(m, '[data-field="code"]').textContent, "482913");
  assert.match(q(m, '[data-field="name_note"]').textContent, /belum terverifikasi/);
  assert.equal(q(m, '[data-field="fingerprint"]').textContent, "ab12 cd34 ef56 7890 ab12 cd34 ef56 7890");
  assert.ok(q(m, "summary"));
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
  assert.equal(q(m, '[role="status"]').textContent, "Pemasangan berhasil");
});

test("pairing gagal diterjemahkan", async () => {
  const m = await open();
  for (const [why, txt] of [["rejected", "ditolak"], ["failed", "gagal"], ["expired", "waktu habis"],
    ["target_window_closed", "buka 'Izinkan pemasangan' di perangkat tujuan, lalu coba lagi"], ["aneh", "aneh"]]) {
    m.ipc.emit(PAIRING, prompt());
    m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: false, peer: null, why });
    assert.equal(q(m, '[role="status"]').textContent, `Pemasangan gagal: ${txt}`);
  }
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
  assert.deepEqual(flags(m, "data-dperm"), { control: true, broadcast: false, clip_read: false, clip_write: false, files_send: false, files_receive: false });
  assert.ok(q(m, '[data-dperm="make_controller"]') === null, "penjawab tanpa make_controller");
  m.ipc.emit(PAIRING, prompt({ initiator: true }));
  assert.deepEqual(flags(m, "data-dperm"), { control: false, broadcast: false, clip_read: false, clip_write: false, files_send: false, files_receive: false, make_controller: false });
  const s = base(); s.me.controller = false;
  m.panel.update(s);
  m.ipc.emit(PAIRING, prompt({ initiator: true }));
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
  for (const [r, t] of [["expired", "Waktu habis"], ["attempts_exhausted", "Percobaan habis"], ["closed", "Ditutup"], ["paired", "Berhasil dipasangkan"]]) {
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
    assert.match(q(m, '[data-field="countdown"]').textContent, /50 detik/);
    assert.match(q(m, '[data-field="attempts"]').textContent, /2/);
    mock.timers.tick(5000);
    assert.match(q(m, '[data-field="countdown"]').textContent, /45 detik/);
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
  const m = await open();
  const row = q(m, `[data-peer="${P3}"]`);
  const click = async (a) => { row.querySelector(`[data-action="${a}"]`).click(); await tick(); };
  q(m, `[data-peer="${P2}"] [data-action="connect"]`).click();
  await click("disconnect"); await click("focus");
  assert.deepEqual(cmds(m, "peer_connect")[0].args, { peer: P2 });
  assert.deepEqual(cmds(m, "peer_disconnect")[0].args, { peer: P3 });
  assert.deepEqual(cmds(m, "focus_set")[0].args, { target: { type: "peer", peer: P3 } });
  q(m, '[data-action="focus-local"]').click(); await tick();
  assert.deepEqual(cmds(m, "focus_set")[1].args, { target: { type: "local" } });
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
  assert.match(q(m, `[data-peer="${P3}"] [data-field="their_perms"]`).textContent, /membaca papan klip/);
});

test("Pasangkan kandidat: ip, ble, tanpa alamat disabled", async () => {
  const s = base();
  s.candidates.push({ name: "Kosong", addresses: [], source: "lan", paired_hint: false, ble_id: null });
  const m = await open(s);
  q(m, '[data-candidate="0"] [data-action="pair"]').click();
  q(m, '[data-candidate="1"] [data-action="pair"]').click();
  assert.deepEqual(cmds(m, "pair_with").map((c) => c.args), [
    { endpoint: { type: "ip", value: "192.168.1.31:24832" } },
    { endpoint: { type: "ble", value: "AA:BB:CC:DD:EE:FF" } },
  ]);
  assert.equal(q(m, '[data-candidate="2"] [data-action="pair"]').getAttribute("disabled"), "");
});

test("bukan pengendali: petunjuk tampil dan reject bukan_pengendali", async () => {
  const s = base(); s.me.controller = false;
  const m = await open(s);
  assert.match(q(m, '[data-hint="controller"]').textContent, /Aktifkan pengendali/);
  assert.ok(q(m, `[data-peer="${P2}"] [data-action="connect"]`));
  const m2 = await open();
  assert.equal(q(m2, '[data-hint="controller"]').textContent, "");
  await remount(m2, base(), { peer_connect: () => { throw { code: "bukan_pengendali", message: "x" }; } });
  q(m2, `[data-peer="${P2}"] [data-action="connect"]`).click();
  await tick();
  assert.match(q(m2, '[role="status"]').textContent, /Aktifkan pengendali/);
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
    assert.equal(q(m, '[data-field="closed_reason"]').textContent, "Percobaan habis");
    assert.ok(q(m, '[data-field="countdown"]') === null, "hitung mundur hilang");
    mock.timers.tick(5000);
    assert.equal(cmds(m, "pairing_open").length, 0);
    m.ipc.emit(PAIRING, prompt());
    m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: false, peer: null, why: "attempts_exhausted" });
    assert.equal(q(m, '[role="status"]').textContent, "Pemasangan gagal: percobaan habis");
    m.panel.unmount();
  } finally { mock.timers.reset(); }
});

test("fingerprint penuh ada di <details>; penjelasan pengendali hanya di pemrakarsa", async () => {
  const m = await open();
  m.ipc.emit(PAIRING, prompt({ initiator: true }));
  const det = q(m, '[role="dialog"] details');
  assert.equal(det.querySelector('[data-field="fingerprint"]').textContent, "ab12 cd34 ef56 7890 ab12 cd34 ef56 7890");
  assert.ok(det.querySelector("summary"));
  assert.match(q(m, '[data-field="controller_note"]').textContent, /dapat membaca data yang diteruskannya/);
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
  assert.match(q(m, `[data-peer="${P3}"] [data-field="caps"]`).textContent, /belum diketahui/);
  m.ipc.emit(PAIRING, prompt({ name: evil }));
  assert.equal(qa(m, "img").length, 0);
  assert.equal(q(m, '[data-field="peer_name"]').textContent, `Nama perangkat: ${evil}`);
});

test("galat tanpa pesan memakai teks Indonesia", async () => {
  const m = await open();
  await remount(m, base(), { peer_disconnect: () => { throw {}; } });
  q(m, `[data-peer="${P3}"] [data-action="disconnect"]`).click();
  await tick();
  assert.equal(q(m, '[role="status"]').textContent, "Terjadi galat.");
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
    assert.match(q(m, '[data-field="countdown"]').textContent, /47 detik/);
    const details = () => q(m, `[data-peer="${P3}"] details`);
    assert.ok(!details().hasAttribute("open"));
    details().setAttribute("open", "");
    const old = q(m, `[data-peer="${P3}"] [data-option="auto_connect"]`);
    old.closest = (sel) => (sel === "[data-peer]" ? q(m, `[data-peer="${P3}"]`) : null);
    m.root.ownerDocument.activeElement = old;
    focused.length = 0;
    m.panel.update(base());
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
  m.ipc.emit(PAIRING, prompt({ name: "PC Kantor" }));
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

test("M-2: hasil gagal tanpa prompt (pair_with -> attempt 7) tetap tampil dan memberi notify", async () => {
  const seen = [];
  const m = await open(base(), { notify: (t, o) => seen.push([t, o]) });
  await remount(m, base(), { pair_with: () => ({ attempt: 7 }) });
  q(m, '[data-candidate="0"] [data-action="pair"]').click();
  await tick();
  assert.match(q(m, '[role="status"]').textContent, /Memasangkan/);
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 7, ok: false, peer: null, why: "closed" });
  assert.equal(q(m, '[role="status"]').textContent, "Pemasangan gagal: jendela pemasangan ditutup");
  assert.deepEqual(seen.at(-1), ["Pemasangan gagal: jendela pemasangan ditutup", { panel: "devices" }]);
  assert.ok(!q(m, '[role="dialog"]'));
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 8, ok: true, peer: P3, why: null });
  assert.equal(q(m, '[role="status"]').textContent, "Pemasangan berhasil");
});

test("M-2: hasil attempt lain tidak menutup dialog yang sedang terbuka", async () => {
  const m = await open();
  m.ipc.emit(PAIRING, prompt({ attempt: 3 }));
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 7, ok: false, peer: null, why: "rejected" });
  assert.ok(q(m, '[role="dialog"]'));
  assert.equal(q(m, '[role="status"]').textContent, "Pemasangan gagal: ditolak");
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

test("M-3: perubahan izin gagal mengembalikan kotak centang ke nilai state", async () => {
  const m = await open();
  await remount(m, base(), { peer_set_perms: () => { throw { code: "x", message: "gagal" }; } });
  const cb = q(m, `[data-peer="${P3}"] [data-perm="control"]`);
  assert.equal(base().peers[0].my_perms.control, true);
  cb.checked = false; cb.dispatch("change");
  await tick();
  assert.equal(q(m, `[data-peer="${P3}"] [data-perm="control"]`).checked, true);
  assert.equal(q(m, '[role="status"]').textContent, "gagal");
});

test("M-3: opsi beruntun memuat keduanya; opsi gagal dikembalikan", async () => {
  const m = await open();
  const row = () => q(m, `[data-peer="${P3}"]`);
  const a = row().querySelector('[data-option="auto_connect"]'); a.checked = false; a.dispatch("change");
  const b = row().querySelector('[data-option="swap_ctrl_cmd"]'); b.checked = false; b.dispatch("change");
  await tick();
  assert.deepEqual(cmds(m, "peer_set_options")[1].args, { peer: P3, auto_connect: false, swap_ctrl_cmd: false });
  await remount(m, base(), { peer_set_options: () => { throw { code: "x", message: "gagal" }; } });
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
      const check = (find, label) => {
        const old = find();
        assert.ok(old, `${label}: elemen ada`);
        m.root.ownerDocument.activeElement = old;
        focused.length = 0;
        m.panel.update(base());
        const fresh = find();
        assert.ok(fresh !== old, `${label}: dibangun ulang`);
        assert.ok(focused.length === 1 && focused[0] === fresh, label);
      };
      check(() => q(m, '[data-action="pairing-close"]'), "Tutup jendela");
      check(() => q(m, '[data-candidate="0"] [data-action="pair"]'), "Pasangkan");
      check(() => q(m, '[data-action="focus-local"]'), "Kembali ke komputer ini");
      q(m, `[data-peer="${P3}"] [data-action="forget"]`).click();
      check(() => q(m, '[data-action="forget-confirm"]'), "Ya, lupakan");
      check(() => q(m, '[data-action="forget-cancel"]'), "Batal");
      const closed = base(); closed.pairing = { open_until: null, attempts_left: 0, closed_reason: "closed" };
      m.panel.update(closed);
      const old = q(m, '[data-action="pairing-open"]');
      m.root.ownerDocument.activeElement = old;
      focused.length = 0;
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
    const first = q(m, '[role="dialog"] summary'), last = q(m, '[data-action="pair-reject"]');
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
  const t = q(m, `[data-peer="${P3}"] [data-field="their_perms"]`).textContent;
  assert.match(t, /menerima berkas yang dikirim perangkat itu/);
  assert.match(t, /mengirim berkas ke perangkat itu/);
});

test("n-11: teks yang terlihat tidak memuat kata 'pairing'", async () => {
  const s = base(); s.peers[0].pending_pair = true;
  s.pairing = { open_until: null, attempts_left: 0, closed_reason: "closed" };
  const m = await open(s);
  m.ipc.emit(PAIRING, prompt({ initiator: true }));
  const bad = [];
  const walk = (n) => {
    for (const t of [n.textContent, n.getAttribute("aria-label"), n.getAttribute("aria-labelledby") && null]) {
      if (t && n.children.length === 0 && /pairing/i.test(t)) bad.push(t);
    }
    if (/pairing/i.test(n.getAttribute("aria-label") ?? "")) bad.push(n.getAttribute("aria-label"));
    n.children.forEach(walk);
  };
  walk(m.root);
  assert.deepEqual(bad, []);
  const w = await open();
  assert.equal(q(w, '[id="dev-h-win"]').textContent, "Pemasangan masuk");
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
  assert.ok(/120 detik/.test(t) && /menolak/.test(t) && /tidak memasangkan/.test(t));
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
  assert.match(q(m, `[data-peer="${P3}"] [data-field="caps"]`).textContent, /Sinkron tata letak/);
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
