import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { UI_DIR, readRawFixtures, mountPanel, lib, Element, createDocument, setupFake } from "./harness.mjs";

const A = "3333333333333333333333333333333333333333333333333333333333333333"; // online, 2 monitor
const B = "2222222222222222222222222222222222222222222222222222222222222222"; // offline, 0 monitor
const C = "4444444444444444444444444444444444444444444444444444444444444444";

const byAttr = (root, a, v) => root.querySelectorAll(`[${a}="${v}"]`);
const row = (root, id) => byAttr(root, "data-peer", id)[0];
const btn = (root, act) => byAttr(root, "data-action", act)[0];
const calls = (m, cmd) => m.ipc.calls().filter((c) => c.cmd === cmd);
const text = (e) => [e.textContent, ...e.children.map(text)].join(" ");
const isOff = (b) => b.getAttribute("aria-disabled") === "true"; // Mulai/Berhenti: aria-disabled (tetap bisa difokus)

// Turunan fixture nyata: tidak ada Broadcast berjalan, peer C online ber-izin, B tetap offline.
function idleRaw() {
  const raw = structuredClone(readRawFixtures());
  const st = raw.state;
  st.os_permissions.accessibility = "granted";
  st.focus = { mode: "local" };
  st.controlled_by = null;
  st.peers[0].their_perms.control = true;
  st.peers[0].their_perms.broadcast = true;
  const c = structuredClone(st.peers[0]);
  c.id = C; c.name = "Laptop Tamu"; c.monitors = [c.monitors[0]];
  st.peers.push(c);
  return raw;
}
const setActive = (st, members) => { st.focus = { mode: "broadcast", members, broadcast_mode: "both" }; return st; };

// ok=true: backend palsu menjawab perintah tanpa handler dengan sukses (panggilan tetap tercatat).
async function idle({ ok = false } = {}) {
  const raw = idleRaw();
  let ctx;
  if (ok) {
    const real = await lib("ipc");
    ctx = { ipc: { ...real, invoke: (c, a) => real.invoke(c, a).catch((e) => { if (e.code === "belum_tersedia") return undefined; throw e; }) } };
  }
  const m = await mountPanel("broadcast", { raw, ctx });
  m.panel.update(raw.state);
  return { m, raw };
}
test("Wayland needs capture before starting Broadcast and retains the selected recipient", async () => {
  const { m, raw } = await idle();
  pick(m, C);
  const state = { ...raw.state, backends:{ session:"wayland", wayland:true, caps:["control_source"] } };
  const start = () => btn(m.root, "start");
  m.panel.update(state);
  assert.ok(isOff(start()));
  assert.match(m.root.querySelector('[data-role="start-why"]').textContent, /Wayland.*edge/i);
  start().click();
  assert.equal(calls(m, "broadcast_start").length, 0);
  m.panel.update({ ...state, focus:{mode:"remote", peer:A} });
  assert.ok(!isOff(start()));
  assert.match(start().textContent, /1 computer/);
  m.panel.update(state);
  assert.ok(isOff(start()));
  m.panel.update({ ...state, backends:{session:"x11", caps:["control_source"]} });
  assert.ok(!isOff(start()));
  m.panel.unmount();
});

test("Broadcast reports physical verification separately from input capture", async () => {
  const { m, raw } = await idle();
  const badge = m.root.querySelector('[data-support="broadcast"]');
  // Nothing has passed yet, so a badge here would not single out Broadcast.
  assert.equal(badge.hidden, true);
  assert.equal(badge.getAttribute("tabindex"), null);
  const cell = { os: "windows", role: "controller", route: "lan", status: "passed" };
  const state = { ...raw.state, backends: { session: "windows" } };
  m.panel.update({ ...state, support: [{ ...cell, feature: "capture" }] });
  assert.equal(badge.hidden, false);
  assert.equal(badge.textContent, "Not tested on this system yet");
  assert.match(badge.getAttribute("aria-label"), /Not yet verified on real computers/);
  assert.equal(badge.getAttribute("tabindex"), "0");
  m.panel.update({ ...state, support: [{ ...cell, feature: "broadcast" }] });
  assert.equal(badge.hidden, true);
  assert.equal(badge.getAttribute("tabindex"), null);
  m.panel.unmount();
});

const pick = (m, id, on = true) => { const b = row(m.root, id).querySelector("input"); b.checked = on; b.dispatch("change"); };

test("render dari fixture: anggota, monitor, mode, tombol", async () => {
  const m = await mountPanel("broadcast");
  m.panel.update(m.raw.state);
  assert.ok(text(m.root).includes("Office PC"));
  assert.ok(text(m.root).includes("Mac Mini"));
  assert.equal(row(m.root, A).querySelector("select").children.length, 2);
  assert.equal(m.root.querySelectorAll("select").length, 2); // 1 perangkat aktif + mode
  assert.equal(row(m.root, B).querySelector("select"), null); // monitor luring tidak ditebak
  assert.ok(btn(m.root, "start") && btn(m.root, "stop"));
  assert.equal(btn(m.root, "start").textContent, "Start broadcast");
});

test("target descriptions follow availability and the review describes the current selection", async () => {
  const { m, raw } = await idle();
  const byId = id => m.root.querySelector(`[id="${id}"]`);
  const description = id => {
    const target = row(m.root, id);
    const note = byId(target.querySelector("input").getAttribute("aria-describedby"));
    assert.ok(note && target.contains(note));
    return note.textContent;
  };
  const title = () => byId(m.root.querySelector("[data-broadcast-review]").getAttribute("aria-labelledby")).textContent;
  assert.equal(description(A), "2 monitors");
  assert.equal(description(B), "Disconnected");
  assert.equal(description(C), "1 monitor");
  assert.equal(title(), "Review selection (0)");
  pick(m, A);
  assert.equal(row(m.root, A).querySelector("input").getAttribute("aria-describedby"), null);
  assert.equal(title(), "Review selection (1)");
  raw.state.peers.reverse();
  m.panel.update(setActive(raw.state, [{ peer: A, monitor: 0 }]));
  assert.equal(description(A), "Receiving broadcast");
  assert.equal(description(B), "Disconnected");
  assert.equal(title(), "Receiving input (1)");
});

test("mulai: anggota + monitor + mode -> broadcast_start berbentuk K-5", async () => {
  const { m } = await idle();
  pick(m, A);
  pick(m, C);
  const sel = row(m.root, A).querySelector("select");
  sel.value = "1"; sel.dispatch("change");
  const mode = m.root.querySelector('select[data-fk="mode"]');
  mode.value = "pointer"; mode.dispatch("change");
  btn(m.root, "start").click();
  const c = calls(m, "broadcast_start");
  assert.equal(c.length, 1);
  assert.deepEqual(c[0].args, { members: [{ peer: A, monitor: 1 }, { peer: C, monitor: 0 }], mode: "pointer" });
  assert.equal(calls(m, "broadcast_stop").length, 0);
});

test("A new local display renumbers Broadcast without changing the selected peer monitor", async () => {
  const { m, raw } = await idle();
  pick(m, A);
  const sel = () => row(m.root, A).querySelector("select");
  sel().value = "1";
  sel().dispatch("change");
  assert.match(sel().children[1].textContent, /^Monitor 3\b/);
  const next = structuredClone(raw.state);
  const local = next.layout.detected[0];
  local.device = next.me.id;
  local.monitors.push({ ...local.monitors[0], id: "win-2" });
  m.panel.update(next);
  assert.equal(sel().value, "1");
  assert.match(sel().children[1].textContent, /^Monitor 4\b/);
  assert.match(text(m.root.querySelector("[data-broadcast-review]")), /Office PC · Monitor 4/);
  btn(m.root, "start").click();
  assert.deepEqual(calls(m, "broadcast_start")[0].args.members, [{ peer: A, monitor: 1 }]);
  m.panel.unmount();
});

test("tiga mode memakai nilai serde persis", async () => {
  for (const v of ["keyboard", "pointer", "both"]) {
    const { m } = await idle();
    pick(m, A);
    const mode = m.root.querySelector('select[data-fk="mode"]');
    mode.value = v; mode.dispatch("change");
    btn(m.root, "start").click();
    assert.equal(calls(m, "broadcast_start")[0].args.mode, v);
  }
});

test("tanpa anggota: mulai nonaktif dan tidak memanggil", async () => {
  const { m } = await idle();
  assert.ok(isOff(btn(m.root, "start")));
  assert.ok(!btn(m.root, "start").hasAttribute("disabled"));
  btn(m.root, "start").click();
  assert.equal(calls(m, "broadcast_start").length, 0);
  pick(m, A);
  assert.ok(!isOff(btn(m.root, "start")));
  pick(m, A, false);
  assert.ok(isOff(btn(m.root, "start")));
});

test("perangkat offline/tanpa izin tidak dikirim; status tidak tersedia", async () => {
  const { m, raw } = await idle();
  assert.equal(row(m.root, B).getAttribute("data-status"), "unavailable");
  assert.ok(text(row(m.root, B)).includes("Disconnected"));
  assert.ok(row(m.root, B).querySelector("input").hasAttribute("disabled"));
  assert.equal(row(m.root, A).getAttribute("data-status"), "ready");
  // Hanya izin yang diberikan tujuan menentukan akses, termasuk saat dua sisi berbeda.
  const peer = raw.state.peers[0];
  peer.my_perms.broadcast = false;
  m.panel.update(raw.state);
  assert.equal(row(m.root, A).getAttribute("data-status"), "ready");
  peer.my_perms.broadcast = true;
  peer.their_perms.broadcast = false;
  m.panel.update(raw.state);
  assert.equal(row(m.root, A).getAttribute("data-status"), "unavailable");
  assert.ok(text(row(m.root, A)).includes("On Office PC, open Devices and allow broadcasting for this computer"));
  peer.their_perms.broadcast = true;
  peer.their_perms.control = false;
  m.panel.update(raw.state);
  assert.ok(text(row(m.root, A)).includes("On Office PC, open Devices and allow control for this computer"));
});

test("status berjalan: siap untuk anggota aktif, dikeluarkan bila hilang dari focus.members", async () => {
  const { m, raw } = await idle({ ok: true });
  pick(m, A); pick(m, C);
  btn(m.root, "start").click();
  await new Promise((r) => setTimeout(r, 0)); // ipc selesai
  // engine menerbitkan Broadcast dengan kedua anggota
  m.panel.update(setActive(structuredClone(raw.state), [{ peer: A, monitor: 0 }, { peer: C, monitor: 0 }]));
  assert.equal(row(m.root, A).getAttribute("data-status"), "ready");
  assert.ok(text(m.root).includes("Broadcasting to 2 computers"));
  assert.ok(isOff(btn(m.root, "start")));
  assert.ok(!isOff(btn(m.root, "stop")));
  // C gagal: dikeluarkan, A lanjut
  m.panel.update(setActive(structuredClone(raw.state), [{ peer: A, monitor: 0 }]));
  assert.equal(row(m.root, C).getAttribute("data-status"), "removed");
  assert.ok(text(row(m.root, C)).includes("Disconnected from broadcast"));
  assert.equal(row(m.root, A).getAttribute("data-status"), "ready");
  // anggota aktif yang kemudian offline -> tidak tersedia
  const off = setActive(structuredClone(raw.state), [{ peer: A, monitor: 0 }]);
  off.peers[0].online = false;
  m.panel.update(off);
  assert.equal(row(m.root, A).getAttribute("data-status"), "unavailable");
  // Broadcast berakhir: status dikeluarkan dilupakan
  m.panel.update(raw.state);
  assert.equal(row(m.root, C).getAttribute("data-status"), "ready");
});

test("fixture asli (focus broadcast): anggota terdaftar tampil aktif", async () => {
  const m = await mountPanel("broadcast");
  const state = structuredClone(m.raw.state);
  m.panel.update(state);
  assert.ok(text(m.root).includes("Broadcasting to 1 computer")); // fixture masih memuat B yang sudah luring
  assert.equal(row(m.root, B).querySelector("input").checked, false);
  assert.equal(row(m.root, A).getAttribute("data-status"), "unavailable"); // fixture asli: izin tujuan tidak diberikan
  assert.equal(row(m.root, B).getAttribute("data-status"), "unavailable"); // offline
  assert.equal(row(m.root, A).querySelector("input").checked, true);
  state.focus.broadcast_mode = "pointer";
  state.focus.members[0].monitor = 1;
  m.panel.update(state);
  assert.equal(row(m.root, A).querySelector("select").value, "1");
  assert.equal(m.root.querySelector('select[data-fk="mode"]').value, "pointer");
});

test("berhenti memanggil broadcast_stop", async () => {
  const m = await mountPanel("broadcast");
  m.panel.update(m.raw.state); // fixture: Broadcast berjalan
  btn(m.root, "stop").click();
  const c = calls(m, "broadcast_stop");
  assert.equal(c.length, 1);
  assert.equal(c[0].args, undefined);
});

test("berhenti nonaktif saat tidak ada Broadcast", async () => {
  const { m } = await idle();
  assert.ok(isOff(btn(m.root, "stop")));
  btn(m.root, "stop").click();
  assert.equal(calls(m, "broadcast_stop").length, 0);
});

test("galat ipc dilaporkan lewat notify dan aria-live", async () => {
  const { m } = await idle();
  pick(m, A);
  btn(m.root, "start").click(); // fake tanpa handler -> belum_tersedia
  await new Promise((r) => setTimeout(r, 0));
  assert.ok(m.notes.some((n) => n.startsWith("Failed:")));
  assert.equal(byAttr(m.root, "data-role", "message")[0].getAttribute("aria-live"), "polite");
});

test("tanpa akses __TAURI__ dan unmount bersih", async () => {
  const src = fs.readFileSync(path.join(UI_DIR, "panels", "broadcast.js"), "utf8");
  assert.ok(!src.includes("__TAURI__"));
  const m = await mountPanel("broadcast");
  m.panel.unmount();
  assert.equal(m.root.children.length, 0);
});

// broadcast_start gagal -> tidak ada penanda "removed" meski Broadcast kemudian aktif dari tempat lain.
test("dikeluarkan hanya setelah broadcast_start berhasil", async () => {
  const { m, raw } = await idle(); // tanpa handler -> broadcast_start gagal
  pick(m, A); pick(m, C);
  btn(m.root, "start").click();
  await new Promise((r) => setTimeout(r, 0));
  assert.ok(m.notes.some((n) => n.startsWith("Failed:")));
  m.panel.update(setActive(structuredClone(raw.state), [{ peer: A, monitor: 0 }, { peer: C, monitor: 0 }]));
  m.panel.update(setActive(structuredClone(raw.state), [{ peer: A, monitor: 0 }]));
  assert.notEqual(row(m.root, C).getAttribute("data-status"), "removed");
});

test("dikeluarkan hanya untuk anggota yang pernah terlihat di focus.members", async () => {
  const { m, raw } = await idle({ ok: true });
  pick(m, A); pick(m, C);
  btn(m.root, "start").click();
  await new Promise((r) => setTimeout(r, 0));
  // engine hanya pernah menerbitkan A (C ditolak sebelum aktif)
  m.panel.update(setActive(structuredClone(raw.state), [{ peer: A, monitor: 0 }]));
  assert.notEqual(row(m.root, C).getAttribute("data-status"), "removed");
});

test("monitor terpilih hilang: tunggu pengguna memilih kembali, termasuk bila sasaran lain tersedia", async () => {
  const { m, raw } = await idle();
  pick(m, A); pick(m, C);
  const sel = row(m.root, A).querySelector("select");
  sel.value = "1"; sel.dispatch("change");
  const s2 = structuredClone(raw.state);
  s2.peers[0].monitors = [s2.peers[0].monitors[0]];
  m.panel.update(s2);
  assert.match(byAttr(m.root, "data-role", "message")[0].textContent, /The selected monitor for Office PC is no longer available/);
  assert.ok(isOff(btn(m.root, "start")));
  btn(m.root, "start").click();
  assert.equal(calls(m, "broadcast_start").length, 0);
  const again = row(m.root, A).querySelector("select");
  assert.equal(again.value, "");
  again.value = "0"; again.dispatch("change");
  btn(m.root, "start").click();
  assert.deepEqual(calls(m, "broadcast_start")[0].args.members, [{ peer: A, monitor: 0 }, { peer: C, monitor: 0 }]);
});

test("urutan monitor berubah: Mulai memakai indeks terkini untuk ID yang dipilih", async () => {
  const { m, raw } = await idle();
  assert.ok(row(m.root, A).querySelector("select").hasAttribute("disabled"));
  pick(m, A);
  const sel = row(m.root, A).querySelector("select");
  sel.value = "1"; sel.dispatch("change");
  const changed = structuredClone(raw.state);
  changed.peers[0].monitors.reverse();
  m.panel.update(changed);
  assert.equal(row(m.root, A).querySelector("select").value, "0");
  btn(m.root, "start").click();
  assert.deepEqual(calls(m, "broadcast_start")[0].args.members, [{ peer: A, monitor: 0 }]);
});

test("Pengendali mati: Mulai menunggu Pengaturan dan memakai snapshot terbaru", async () => {
  const { m, raw } = await idle();
  pick(m, A);
  raw.state.me.controller = false;
  m.panel.update(raw.state);
  assert.ok(isOff(btn(m.root, "start")));
  btn(m.root, "start").click();
  assert.equal(calls(m, "broadcast_start").length, 0);
  const opened = [];
  m.ctx.show = (panel) => opened.push(panel);
  m.root.querySelector('[data-role="controller-hint"]').querySelector("button").click();
  assert.deepEqual(opened, ["settings"]);
  raw.state.me.controller = true;
  m.panel.update(raw.state);
  assert.ok(!isOff(btn(m.root, "start")));
});

// fokus pulih ke kontrol setara dan wilayah aria-live tidak dibuat ulang antar snapshot.
test("fokus dan wilayah aria-live bertahan antar snapshot", async () => {
  const had = Object.hasOwn(Element.prototype, "focus");
  Element.prototype.focus = function () { this.ownerDocument.activeElement = this; };
  try {
    const { m, raw } = await idle();
    const live = [byAttr(m.root, "data-role", "state")[0], byAttr(m.root, "data-role", "message")[0]];
    const box = row(m.root, A).querySelector("input");
    box.focus();
    box.checked = true; box.dispatch("change");
    m.panel.update(structuredClone(raw.state));
    const now = m.doc.activeElement;
    assert.equal(now.getAttribute("aria-label"), "Select Office PC");
    assert.ok(m.root.querySelectorAll("input").includes(now), "elemen berfokus harus tetap di dalam panel");
    assert.ok(byAttr(m.root, "data-role", "state")[0] === live[0]);
    assert.ok(byAttr(m.root, "data-role", "message")[0] === live[1]);
  } finally { if (!had) delete Element.prototype.focus; }
});

// ---------------------------------------------------------------- Perbaikan 2 (review ulang 1)
const tick = () => new Promise((r) => setTimeout(r, 0));
const fk = (m, k) => m.root.querySelectorAll("[data-fk]").find((e) => e.getAttribute("data-fk") === k);
/** Fokus tiruan yang menolak elemen `disabled` (seperti browser) dan mencatat opsi focus(). */
async function withFocus(fn) {
  const opts = [];
  Element.prototype.focus = function (o) { if (this.hasAttribute("disabled")) return; opts.push(o); this.ownerDocument.activeElement = this; };
  try { await fn(opts); } finally { delete Element.prototype.focus; }
}
const inside = (m, e) => m.root.querySelectorAll("[data-fk]").includes(e);

test("N-1: snapshot identik / perubahan di luar Broadcast tidak membangun ulang select dan tombol", async () => {
  const { m, raw } = await idle();
  pick(m, A);
  const keys = [`b:${A}|monitor`, `b:${A}|pick`, "mode", "start", "stop"];
  const before = keys.map((k) => fk(m, k));
  before.forEach((e, i) => assert.ok(e, keys[i]));
  m.panel.update(structuredClone(raw.state));
  const s2 = structuredClone(raw.state);
  s2.transfers[0].done += 1000; // snapshot progres transfer
  m.panel.update(s2);
  keys.forEach((k, i) => assert.ok(fk(m, k) === before[i], `${k} dibangun ulang`));
  // perubahan yang relevan tetap dirender
  const s3 = structuredClone(raw.state);
  s3.peers[0].online = false;
  m.panel.update(s3);
  assert.equal(row(m.root, A).getAttribute("data-status"), "unavailable");
});

test("N-3/N-2: fokus keyboard tidak jatuh ke body setelah Mulai dan Berhenti; focus() memakai preventScroll", async () => {
  await withFocus(async (opts) => {
    const { m, raw } = await idle({ ok: true });
    pick(m, A);
    fk(m, `b:${A}|pick`).focus();
    btn(m.root, "start").focus();
    opts.length = 0; // hanya focus() dari panel yang diperiksa
    btn(m.root, "start").click(); // busy
    assert.ok(inside(m, m.doc.activeElement), "saat busy");
    await tick();
    m.panel.update(setActive(structuredClone(raw.state), [{ peer: A, monitor: 0 }]));
    assert.ok(inside(m, m.doc.activeElement), "setelah aktif");
    // kotak centang berfokus yang menjadi disabled saat aktif -> fokus ke Berhenti
    const s2 = setActive(structuredClone(raw.state), [{ peer: A, monitor: 0 }]);
    s2.peers[0].name = "PC Kantor 2"; // paksa render ulang
    m.doc.activeElement = fk(m, `b:${A}|pick`);
    m.panel.update(s2);
    assert.equal(m.doc.activeElement.getAttribute("data-fk"), "stop");
    btn(m.root, "stop").click();
    assert.ok(inside(m, m.doc.activeElement), "Berhenti busy");
    await tick();
    m.panel.update(structuredClone(raw.state));
    assert.ok(inside(m, m.doc.activeElement), "setelah berhenti");
    assert.ok(opts.length >= 1, "focus() dipanggil");
    assert.ok(opts.every((o) => o?.preventScroll === true), JSON.stringify(opts));
  });
});

test("N-4d: Broadcast berakhir lalu Broadcast lain dari sumber lain: tidak ada penanda dikeluarkan basi", async () => {
  const { m, raw } = await idle({ ok: true });
  pick(m, A); pick(m, C);
  btn(m.root, "start").click();
  await tick();
  m.panel.update(setActive(structuredClone(raw.state), [{ peer: A, monitor: 0 }, { peer: C, monitor: 0 }]));
  m.panel.update(structuredClone(raw.state)); // berakhir
  m.panel.update(setActive(structuredClone(raw.state), [{ peer: A, monitor: 0 }, { peer: C, monitor: 0 }])); // dari tempat lain
  m.panel.update(setActive(structuredClone(raw.state), [{ peer: A, monitor: 0 }]));
  assert.notEqual(row(m.root, C).getAttribute("data-status"), "removed");
});

test("N-4d: Berhenti berhasil melupakan penanda walau snapshot non-aktif tergabung", async () => {
  const { m, raw } = await idle({ ok: true });
  pick(m, A); pick(m, C);
  btn(m.root, "start").click();
  await tick();
  m.panel.update(setActive(structuredClone(raw.state), [{ peer: A, monitor: 0 }, { peer: C, monitor: 0 }]));
  btn(m.root, "stop").click();
  await tick();
  // snapshot berikutnya sudah Broadcast lain (dari tempat lain), tanpa snapshot non-aktif di antaranya
  m.panel.update(setActive(structuredClone(raw.state), [{ peer: A, monitor: 0 }, { peer: C, monitor: 0 }]));
  m.panel.update(setActive(structuredClone(raw.state), [{ peer: A, monitor: 0 }]));
  assert.notEqual(row(m.root, C).getAttribute("data-status"), "removed");
});

test("N-6: pesan yang sama berturut-turut tetap diumumkan ulang", async () => {
  const { m } = await idle(); // tanpa handler -> broadcast_start gagal
  pick(m, A);
  const live = byAttr(m.root, "data-role", "message")[0];
  btn(m.root, "start").click();
  await tick();
  const t1 = live.textContent;
  btn(m.root, "start").click();
  await tick();
  assert.match(t1, /^Failed:/);
  assert.notEqual(live.textContent, t1);
  assert.equal(live.textContent.trim(), t1.trim());
});

// ---------------------------------------------------------------- Perbaikan 3 (review ulang 2: R2-2)

test("R2-2c: nama peer berubah -> label baris dan kontrol ikut berubah", async () => {
  const { m, raw } = await idle();
  const s2 = structuredClone(raw.state);
  s2.peers.find((p) => p.id === A).name = "PC Rumah";
  m.panel.update(s2);
  assert.ok(text(row(m.root, A)).includes("PC Rumah"), text(row(m.root, A)));
  assert.equal(fk(m, `b:${A}|pick`).getAttribute("aria-label"), "Select PC Rumah");
  assert.equal(fk(m, `b:${A}|monitor`).getAttribute("aria-label"), "Monitor for PC Rumah");
});

test("R2-2e: jumlah monitor berubah -> opsi <select> ikut berubah", async () => {
  const { m, raw } = await idle();
  assert.equal(fk(m, `b:${A}|monitor`).children.length, 2);
  const s2 = structuredClone(raw.state);
  const p = s2.peers.find((x) => x.id === A);
  p.monitors.push({ ...p.monitors[1], id: "win-3", w: 800, h: 600 });
  m.panel.update(s2);
  const sel = fk(m, `b:${A}|monitor`);
  assert.equal(sel.children.length, 3);
  assert.match(sel.children[2].textContent, /Monitor 4 · 800 × 600/);
});

// ---------------------------------------------------------------- WS-40/S3 (tiket K-19, review-WS-52-ulang-3 N3-1/N3-2)

test("N3-1: IPC yang selesai setelah unmount tidak memasang kerangka lagi", async () => {
  const { m } = await idle({ ok: true });
  let release;
  m.ipc.useFake({ state: m.raw.state, handlers: { broadcast_start: () => new Promise((r) => { release = r; }) } });
  pick(m, A);
  btn(m.root, "start").click();
  assert.ok(release, "broadcast_start tertunda");
  m.panel.unmount();
  release();
  await new Promise((r) => setTimeout(r, 0));
  assert.ok(m.root.children.length === 0, "panel muncul lagi setelah unmount");
  m.panel.update(m.raw.state);
  assert.ok(m.root.children.length === 0, "update setelah unmount memasang panel");
});

test("N3-2: fokus di luar panel (kontrol panel lain ber-data-fk sama) tidak ditarik ke panel ini", async () => {
  const { m } = await idle({ ok: true });
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); };
  try {
    const doc = m.root.ownerDocument;
    const outside = new Element("button", doc);
    outside.setAttribute("data-fk", "start");
    doc.activeElement = outside;
    m.panel.update(m.raw.state);
    assert.ok(focused.length === 0, "panel merebut fokus dari luar");
    // pembanding: fokus di dalam panel tetap dipulihkan ke kontrol setara
    const inside = btn(m.root, "start");
    assert.ok(inside.getAttribute("data-fk") === "start");
    doc.activeElement = inside;
    m.panel.update(m.raw.state);
    assert.ok(focused.length === 0, "fokus sudah di kontrol yang benar: tidak perlu memanggil focus");
  } finally { delete Element.prototype.focus; }
});

// ---- audit UI/UX 2 ----
test("Mulai siaran nonaktif menyebut apa yang kurang", async () => {
  const { m, raw } = await idle();
  const why = () => byAttr(m.root, "data-role", "start-why")[0];
  assert.ok(!why().hidden);
  assert.match(why().textContent, /Select at least one available target computer/);
  assert.equal(btn(m.root, "start").getAttribute("aria-describedby"), "bc-start-why");
  pick(m, A);
  assert.ok(why().hidden);
  assert.ok(!btn(m.root, "start").hasAttribute("aria-describedby"));
  // Monitor pilihan hilang: alasan menyebut perangkatnya.
  const st = structuredClone(raw.state);
  st.peers[0].monitors = st.peers[0].monitors.map((mon) => ({ ...mon, id: `${mon.id}-baru` }));
  m.panel.update(st);
  assert.match(why().textContent, /The selected monitor for Office PC is no longer available\. Choose another monitor/);
});

test("monitor terakhir perangkat terpilih hilang: petunjuk tidak menyuruh memilih dari pemilih kosong", async () => {
  const { m, raw } = await idle();
  pick(m, A);
  const st = structuredClone(raw.state);
  st.peers[0].monitors = [];
  m.panel.update(st);
  const why = byAttr(m.root, "data-role", "start-why")[0];
  assert.match(why.textContent, /No monitors are detected on Office PC\. Deselect the computer or reconnect its monitor/);
  assert.doesNotMatch(why.textContent, /Choose another monitor/);
  assert.ok(isOff(btn(m.root, "start")));
});

test("pengumuman monitor hilang sama dengan petunjuk tombol Mulai", async () => {
  const notes = [];
  const { m, raw } = await idle();
  m.ctx.notify = (t) => notes.push(t);
  pick(m, A);
  const st = structuredClone(raw.state);
  st.peers[0].monitors = [];
  m.panel.update(st);
  const why = byAttr(m.root, "data-role", "start-why")[0].textContent;
  assert.equal(notes.at(-1), why);
  assert.doesNotMatch(notes.at(-1), /Choose another monitor/);
  assert.equal(byAttr(m.root, "data-role", "message")[0].textContent.replace(/\u00a0$/, ""), why);
});

test("pengumuman diperbarui bila monitor terakhir ikut hilang setelah pilihan hilang", async () => {
  const notes = [];
  const { m, raw } = await idle();
  m.ctx.notify = (t) => notes.push(t);
  pick(m, A);
  const st = structuredClone(raw.state);
  st.peers[0].monitors = st.peers[0].monitors.map((mon) => ({ ...mon, id: `${mon.id}-baru` }));
  m.panel.update(st);
  assert.match(notes.at(-1), /Choose another monitor/);
  const st2 = structuredClone(st);
  st2.peers[0].monitors = [];
  m.panel.update(st2);
  const why = byAttr(m.root, "data-role", "start-why")[0].textContent;
  const live = byAttr(m.root, "data-role", "message")[0].textContent.replace(/\u00a0$/, "");
  assert.equal(live, why);
  assert.equal(notes.at(-1), why);
  assert.match(why, /No monitors are detected/);
});

test("pengumuman monitor hilang dibersihkan saat pengguna memilih monitor pengganti", async () => {
  const { m, raw } = await idle();
  pick(m, A);
  const st = structuredClone(raw.state);
  st.peers[0].monitors = st.peers[0].monitors.map((mon) => ({ ...mon, id: `${mon.id}-baru` }));
  m.panel.update(st);
  const live = () => byAttr(m.root, "data-role", "message")[0].textContent;
  assert.match(live(), /Choose another monitor/);
  const sel = row(m.root, A).querySelector("select");
  sel.value = "0";
  sel.dispatch("change", { target: sel });
  assert.equal(live().replace(/\u00a0$/, ""), "");
  assert.ok(!isOff(btn(m.root, "start")));
});

test("pemberitahuan shell monitor hilang ditarik saat pilihan diperbaiki", async () => {
  const shown = [];
  const dismissed = [];
  const { m, raw } = await idle();
  let seq = 0;
  m.ctx.notify = (t) => { shown.push(t); return ++seq; };
  m.ctx.dismiss_notice = (id) => dismissed.push(id);
  pick(m, A);
  const st = structuredClone(raw.state);
  st.peers[0].monitors = st.peers[0].monitors.map((mon) => ({ ...mon, id: `${mon.id}-baru` }));
  m.panel.update(st);
  const id = seq;
  const sel = row(m.root, A).querySelector("select");
  sel.value = "0";
  sel.dispatch("change", { target: sel });
  assert.deepEqual(dismissed, [id]);
});

test("review names each monitor and input, and only confirmed receivers count after start", async () => {
  const { m, raw } = await idle({ ok: true });
  pick(m, A); pick(m, C);
  const mode = fk(m, "mode");
  mode.value = "keyboard";
  mode.dispatch("change");
  const monitor = fk(m, `b:${A}|monitor`);
  monitor.value = "1";
  monitor.dispatch("change");
  const review = () => text(m.root.querySelector("[data-broadcast-review]"));
  assert.match(review(), /Office PC · Monitor 3.*Laptop Tamu · Monitor 5/);
  assert.equal(btn(m.root, "start").textContent, "Start keyboard broadcast to 2 computers");
  btn(m.root, "start").click();
  await tick();
  btn(m.root, "start").click();
  assert.equal(calls(m, "broadcast_start").length, 1);
  assert.match(text(m.root), /Waiting for the computers/);
  assert.doesNotMatch(text(m.root), /Broadcasting to/);
  const next = setActive(structuredClone(raw.state), [{ peer: A, monitor: 1 }, { peer: C, monitor: 0 }]);
  next.focus.evicted = [C];
  next.focus.broadcast_mode = "keyboard";
  m.panel.update(next);
  assert.match(text(m.root), /Broadcasting to 1 computer · Keyboard · 2 requested/);
  assert.match(review(), /Office PC · Monitor 3/);
  assert.ok(m.root.querySelector("[data-broadcast-live]"));
  assert.equal(m.root.querySelector("[data-broadcast-live]").getAttribute("tabindex"), "0", "the live list can be scrolled from the keyboard");
  assert.ok(m.root.querySelector('[data-number="3"]'));
  assert.doesNotMatch(review(), /Laptop Tamu/);
  assert.equal(row(m.root, C).getAttribute("data-status"), "removed");
  m.panel.update(raw.state);
  assert.match(text(m.root), /Broadcast ended/);
  assert.ok(isOff(btn(m.root, "start")));
  assert.equal(fk(m, `b:${A}|pick`).checked, false);
  m.panel.unmount();
});

test("a local snapshot before the first grant keeps Broadcast cancellable", async () => {
  await withFocus(async () => {
    const { m, raw } = await idle({ ok: true });
    const hiddenReturn = m.doc.createElement("button");
    hiddenReturn.setAttribute("data-session-return", "");
    hiddenReturn.hidden = true;
    m.doc.querySelector("[data-sidebar]").append(hiddenReturn);
    pick(m, A);
    btn(m.root, "start").focus();
    btn(m.root, "start").click();
    await tick();
    m.panel.update(raw.state);
    const cancel = btn(m.root, "stop");
    assert.equal(cancel.hidden, false);
    assert.equal(isOff(cancel), false);
    assert.equal(m.doc.activeElement, cancel);
    assert.doesNotMatch(text(m.root), /Receiving broadcast/);
    cancel.click();
    cancel.click();
    await tick();
    assert.equal(calls(m, "broadcast_stop").length, 1);
    assert.doesNotMatch(text(m.root), /Waiting for the computers/);
    assert.equal(btn(m.root, "start").hidden, false);
    assert.equal(m.doc.activeElement, btn(m.root, "start"));
    m.panel.update({ ...raw.state, broadcast_finished: 1 });
    assert.match(text(m.root), /Broadcast cancelled/);
    assert.doesNotMatch(text(m.root), /Stop requested/);
    m.panel.unmount();
  });
});

test("a Broadcast rejection ends the wait even when the first snapshot arrives before the IPC reply", async () => {
  for (const beforeReply of [false, true]) {
    const { m, raw } = await idle({ ok: true });
    const remote = { ...raw.state, focus: {mode:"remote", peer:C}, broadcast_finished:7 };
    m.panel.update(remote);
    pick(m, A);
    btn(m.root, "start").click();
    if (!beforeReply) await tick();
    m.panel.update({ ...remote, broadcast_finished:8 });
    await tick();
    assert.equal(isOff(btn(m.root, "start")), false);
    assert.equal(btn(m.root, "stop").hidden, true);
    assert.doesNotMatch(text(m.root), /Waiting for the computers/);
    assert.equal(calls(m, "broadcast_stop").length, 0);
    m.panel.unmount();
  }
});

async function toolbarBroadcast(t, { panel = true, hang = false } = {}) {
  const raw = idleRaw();
  const local = { ...raw.state, focus: { mode: "local" }, shared_controllers: [], pointer_on: null, broadcast_finished: 7,
    backends: { ...raw.state.backends, session: "windows", caps: ["control_source"] } };
  const active = setActive(structuredClone(local), [{ peer: A, monitor: 0 }]);
  const doc = createDocument(panel ? ["home", "broadcast"] : ["home"]);
  const { ipc, fake } = await setupFake(raw);
  let snapshot = local;
  const replies = [];
  const publish = state => { snapshot = state; ipc.emit(ipc.EVENTS.state, state); };
  ipc.useFake({ ...fake, handlers: { ...fake.handlers,
    app_state: () => structuredClone(snapshot),
    broadcast_start: () => {},
    broadcast_stop: () => hang ? new Promise((resolve, reject) => replies.push({ resolve, reject })) : undefined,
    take_over: () => {},
  } });
  const shell = await (await import("../ui/app.js")).start(doc);
  t.after(() => shell.stop());
  if (panel) shell.show("broadcast", true);
  const root = doc.querySelector('[data-panel="broadcast"]');
  const stop = doc.querySelector("[data-session-return]");
  const check = doc.querySelector("[data-check-session]");
  const count = cmd => ipc.calls().filter(c => c.cmd === cmd).length;
  const started = count("app_state");
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const advance = async ms => { t.mock.timers.tick(ms); await new Promise(setImmediate); };
  return { local, active, root, stop, check, replies, publish, advance,
    nextRead: next => { snapshot = next; },
    stops: () => count("broadcast_stop"), reads: () => count("app_state") - started, count };
}

for (const hang of [false, true]) {
  test("the toolbar shares a pending Broadcast cancellation through a late active state " + hang, async t => {
    const { root, active, stop, publish, advance, stops, reads, check } = await toolbarBroadcast(t, { hang });
    pick({ root }, A);
    btn(root, "start").click();
    btn(root, "stop").click();
    await advance(100);
    publish(active);
    assert.equal(stop.textContent, "Stop Broadcast");
    assert.ok(isOff(stop));
    stop.click();
    await advance(4899);
    assert.equal(stops(), 1);
    assert.equal(reads(), 0);
    assert.ok(check.hidden);
    await advance(1);
    assert.equal(reads(), 1);
    assert.equal(stops(), 1);
    assert.ok(!isOff(stop));
    assert.ok(!check.hidden);
    stop.click();
    await new Promise(setImmediate);
    assert.equal(stops(), 2);
    assert.ok(isOff(stop));
  });
}

for (const panel of [true, false]) {
  test("the toolbar reads Broadcast status once after five seconds, mounted panel " + panel, async t => {
    const { local, active, stop, publish, advance, stops, reads, nextRead, check } = await toolbarBroadcast(t, { panel });
    publish(active);
    stop.click();
    await new Promise(setImmediate);
    assert.ok(isOff(stop));
    await advance(4999);
    assert.equal(reads(), 0);
    assert.ok(check.hidden && isOff(stop));
    nextRead({ ...local, broadcast_finished: 8 });
    await advance(1);
    assert.equal(reads(), 1);
    assert.equal(stops(), 1);
    assert.ok(stop.hidden && check.hidden);
    await advance(15000);
    assert.equal(reads(), 1);
  });

  test("the toolbar releases a different Broadcast even without a local snapshot " + panel, async t => {
    const { active, stop, publish, replies, advance, stops, reads, check } = await toolbarBroadcast(t, { panel, hang: true });
    publish(active);
    stop.click();
    await new Promise(setImmediate);
    assert.ok(isOff(stop));
    publish({ ...active, broadcast_finished: 8 });
    assert.ok(!isOff(stop));
    assert.ok(check.hidden);
    stop.click();
    await new Promise(setImmediate);
    assert.equal(stops(), 2);
    replies[0].reject(new Error("old stop"));
    await advance(200);
    assert.ok(isOff(stop));
    publish({ ...active, broadcast_finished: 9 });
    await advance(6000);
    assert.equal(reads(), 0);
    assert.ok(!isOff(stop));
  });
}

test("the toolbar keeps Take back control available during a pending Broadcast stop", async t => {
  const { active, stop, publish, stops, count } = await toolbarBroadcast(t, { hang: true });
  publish(active);
  stop.click();
  publish({ ...active, controlled_by: { peer: A } });
  assert.equal(stop.textContent, "Take back control");
  assert.ok(!isOff(stop));
  stop.click();
  await new Promise(setImmediate);
  assert.equal(count("take_over"), 1);
  assert.equal(stops(), 1);
});

test("the shell owns Stop Broadcast and receives keyboard focus after starting", async () => {
  await withFocus(async () => {
    const { m, raw } = await idle({ ok: true });
    const globalStop = m.doc.createElement("button");
    globalStop.setAttribute("data-session-return", "");
    m.doc.querySelector("[data-sidebar]").append(globalStop);
    pick(m, A);
    btn(m.root, "start").focus();
    btn(m.root, "start").click();
    await tick();
    m.panel.update(setActive(structuredClone(raw.state), []));
    assert.match(text(m.root), /Starting Broadcast/);
    assert.doesNotMatch(text(m.root), /Broadcasting to 0/);
    assert.equal(btn(m.root, "stop"), undefined);
    assert.equal(m.doc.activeElement, globalStop);
    const summary = m.root.querySelector('[data-role="state"]');
    assert.equal(summary.hidden, false, "the requested count differs from the confirmed count");
    m.panel.update(setActive(structuredClone(raw.state), [{ peer: A, monitor: 0 }]));
    assert.equal(summary.hidden, true, "the shell already shows the confirmed session");
    m.panel.update(raw.state);
    assert.equal(summary.hidden, false);
    m.panel.unmount();
  });
});

test("a changed selection, pending pairing or incoming control cannot activate a stale broadcast", async () => {
  const { m, raw } = await idle();
  pick(m, A);
  const stale = btn(m.root, "start");
  pick(m, C);
  stale.click();
  const held = structuredClone(raw.state);
  held.peers[0].pending_pair = true;
  m.panel.update(held);
  assert.match(text(m.root), /Finish pairing/);
  btn(m.root, "start").click();
  m.panel.update({ ...raw.state, controlled_by: { peer: A } });
  assert.match(text(m.root), /Take back control before starting/);
  btn(m.root, "start").click();
  assert.equal(calls(m, "broadcast_start").length, 0);
});

test("Broadcast pauses on lock and retains its own Stop when the shell offers Take back control", async () => {
  const { m, raw } = await idle({ ok: true });
  const action = m.doc.createElement("button");
  action.setAttribute("data-session-return", "");
  m.doc.querySelector("[data-sidebar]").append(action);
  pick(m, A);
  const start = btn(m.root, "start");
  m.panel.update({ ...raw.state, session_blocked: true });
  assert.ok(isOff(btn(m.root, "start")));
  assert.match(byAttr(m.root, "data-role", "start-why")[0].textContent, /unlock/i);
  start.click();
  btn(m.root, "start").click();
  assert.equal(calls(m, "broadcast_start").length, 0);
  m.panel.update(raw.state);
  assert.ok(!isOff(btn(m.root, "start")));
  const live = setActive(structuredClone(raw.state), [A]);
  m.panel.update(live);
  assert.equal(btn(m.root, "stop"), undefined);
  m.panel.update({ ...live, shared_controllers: [{ device: C }] });
  const stop = btn(m.root, "stop");
  assert.ok(stop && !stop.hidden);
  stop.click();
  assert.equal(calls(m, "broadcast_stop").length, 1);
  m.panel.unmount();
});

test("an ID-only Broadcast snapshot can name its recipient without claiming a monitor", async () => {
  const { m, raw } = await idle();
  m.panel.update(setActive(raw.state, [A]));
  assert.equal(row(m.root, A).querySelector("input").checked, true);
  assert.equal(row(m.root, A).querySelector("select"), null);
  const review = text(m.root.querySelector("[data-broadcast-review]"));
  assert.match(review, /Office PC/);
  assert.doesNotMatch(review, /Monitor/);
  m.panel.unmount();
});

test("Broadcast pins the selected monitor and exact connection without trusting an old button", async t => {
  const { m, raw } = await idle();
  t.after(() => m.panel.unmount());
  const p = raw.state.peers.find(p => p.id === A);
  p.caps.push("broadcast_target");
  p.session = "9007199254740993";
  m.panel.update(raw.state);
  pick(m, A);
  const stale = btn(m.root, "start");
  p.monitors.reverse();
  m.panel.update(raw.state);
  stale.click();
  assert.equal(calls(m, "broadcast_start").length, 0);
  btn(m.root, "start").click();
  assert.deepEqual(calls(m, "broadcast_start")[0].args.members,
    [{ peer: A, monitor: 1, review: {session: p.session, monitor_id: "win-1"} }]);
});

test("Broadcast stays local when input access is missing or a shared controller is active", async t => {
  const { m, raw } = await idle();
  t.after(() => m.panel.unmount());
  const s = raw.state;
  const p = s.peers.find(p => p.id === A);
  pick(m, A);
  const check = text => {
    m.panel.update(s);
    const start = btn(m.root, "start");
    assert.ok(isOff(start));
    assert.match(m.root.querySelector('[data-role="start-why"]').textContent, text);
    start.click();
    assert.equal(calls(m, "broadcast_start").length, 0);
  };
  s.shared_controllers = [{device:C}];
  check(/Take back control/);
  s.shared_controllers = [];
  s.backends = {session:"windows",caps:[]};
  check(/cannot capture/);
  s.backends.caps = ["control_source"];
  p.session = "24";
  p.caps = ["control_target", "pointer_absolute"];
  check(/cannot receive Broadcast/);
  p.caps.push("broadcast_target");
  m.panel.update(s);
  assert.ok(!isOff(btn(m.root, "start")));
});

test("a failed input source blocks Broadcast until recovery and preserves the selection", async () => {
  const { m, raw } = await idle({ ok: true });
  const pick = row(m.root, A).querySelector("input");
  pick.checked = true;
  pick.dispatch("change");
  assert.ok(!isOff(btn(m.root, "start")));
  for (const capture of ["failed", "permission_denied", "starting"]) {
    m.panel.update({ ...raw.state, capture });
    assert.ok(isOff(btn(m.root, "start")));
    assert.equal(!!btn(m.root, "capture"), capture !== "starting");
    btn(m.root, "start").click();
    assert.equal(calls(m, "broadcast_start").length, 0);
  }
  m.panel.update({ ...raw.state, capture: "running" });
  assert.ok(!isOff(btn(m.root, "start")));
  assert.equal(calls(m, "retry_capture").length, 0);
  m.panel.unmount();
});

test("a reconnected recipient needs a fresh monitor choice without losing the other recipients", async t => {
  for (const offlineEvent of [true, false]) {
    const { m, raw } = await idle({ ok: true });
    t.after(() => m.panel.unmount());
    const snapshot = structuredClone(raw.state);
    const p = snapshot.peers.find(p => p.id === A);
    const unaffected = snapshot.peers.find(p => p.id === C);
    for (const [peer, session] of [[p, "41"], [unaffected, "9"]]) {
      peer.session = session;
      peer.caps.push("broadcast_target");
    }
    m.panel.update(snapshot);
    pick(m, A);
    pick(m, C);
    const oldStart = btn(m.root, "start");
    if (offlineEvent) {
      p.online = false;
      p.session = null;
      m.panel.update(snapshot);
      assert.ok(isOff(btn(m.root, "start")));
    }
    p.online = true;
    p.session = "42";
    m.panel.update(snapshot);
    assert.ok(isOff(btn(m.root, "start")));
    assert.match(m.root.querySelector('[data-role="start-why"]').textContent, /Office PC reconnected.*monitor/i);
    assert.equal(row(m.root, C).querySelector("select").value, "0");
    assert.equal(row(m.root, A).querySelector("select").value, "");
    oldStart.click();
    btn(m.root, "start").click();
    assert.equal(calls(m, "broadcast_start").length, 0);
    const review = row(m.root, A).querySelector("select");
    review.value = "0";
    review.dispatch("change");
    btn(m.root, "start").click();
    assert.deepEqual(calls(m, "broadcast_start")[0].args.members.map(p => p.review.session), ["42", "9"]);
    m.panel.unmount();
  }
});

test("Stop stays available when active input arrives before the start reply", async t => {
  const { m, raw } = await idle({ ok: true });
  t.after(() => m.panel.unmount());
  let confirm;
  m.ipc.useFake({ state: raw.state, handlers: {
    broadcast_start: () => new Promise(r => { confirm = r; }),
    broadcast_stop: () => undefined,
  } });
  pick(m, A);
  btn(m.root, "start").click();
  m.panel.update(setActive(structuredClone(raw.state), [A]));
  const stop = btn(m.root, "stop");
  assert.ok(!isOff(stop));
  stop.click();
  assert.equal(calls(m, "broadcast_stop").length, 1);
  m.panel.update({ ...raw.state, broadcast_finished: 1 });
  confirm();
  await tick();
  assert.equal(btn(m.root, "stop").hidden, true);
  assert.doesNotMatch(text(m.root), /Waiting for the computers/);
});

for (const reply of ["resolve", "reject", "lost"]) {
  test("Broadcast can cancel a stalled start without a second start, reply " + reply, async t => {
    await withFocus(async () => {
      const { m, raw } = await idle({ ok: true });
      t.after(() => m.panel.unmount());
      t.mock.timers.enable({ apis: ["setTimeout"] });
      let accept, refuse, done;
      m.ipc.useFake({ state: raw.state, handlers: {
        broadcast_start: () => new Promise((ok, fail) => { accept = ok; refuse = fail; }),
        broadcast_stop: () => new Promise(ok => { done = ok; }),
      } });
      pick(m, A);
      const start = btn(m.root, "start");
      start.focus();
      start.click();
      t.mock.timers.tick(5000);
      const cancel = btn(m.root, "stop");
      assert.equal(cancel.hidden, false);
      assert.equal(cancel.textContent, "Cancel Broadcast");
      assert.ok(!isOff(cancel));
      assert.equal(m.doc.activeElement, cancel);
      assert.match(text(m.root), /Still waiting for confirmation/);
      assert.doesNotMatch(text(m.root), /Broadcasting to 1 computer/);
      start.click();
      btn(m.root, "start").click();
      assert.equal(calls(m, "broadcast_start").length, 1);
      assert.equal(calls(m, "broadcast_stop").length, 0);
      cancel.click();
      cancel.click();
      assert.equal(calls(m, "broadcast_stop").length, 1);
      assert.ok(isOff(btn(m.root, "stop")));
      m.panel.update({ ...raw.state, broadcast_finished: 1 });
      if (reply === "resolve") accept();
      if (reply === "reject") refuse({ message: "Old start failed" });
      done();
      await new Promise(setImmediate);
      t.mock.timers.tick(10000);
      assert.equal(btn(m.root, "stop").hidden, true);
      assert.ok(!isOff(btn(m.root, "start")));
      assert.equal(m.doc.activeElement, btn(m.root, "start"));
      assert.doesNotMatch(text(m.root), /Still waiting|Old start failed|Stop requested/);
      assert.equal(calls(m, "broadcast_stop").length, 1);
    });
  });
}

for (const lateFocus of [false, true]) {
  for (const stalledStart of [false, true]) {
    test("a previous cancellation cannot release a new Broadcast " + lateFocus + " " + stalledStart, async t => {
      await withFocus(async () => {
        const { m, raw } = await idle({ ok: true });
        t.after(() => m.panel.unmount());
        t.mock.timers.enable({ apis: ["setTimeout"] });
        let finishStart;
        const first = { ...raw.state, broadcast_finished: 7 };
        m.panel.update(first);
        m.ipc.useFake({ state: first, handlers: {
          broadcast_start: () => stalledStart ? new Promise(done => { finishStart = done; }) : undefined,
          broadcast_stop: () => undefined,
        } });
        pick(m, A);
        btn(m.root, "start").focus();
        btn(m.root, "start").click();
        const oldStop = btn(m.root, "stop");
        oldStop.click();
        await new Promise(setImmediate);
        const premature = btn(m.root, "start");
        premature.click();
        assert.equal(calls(m, "broadcast_start").length, 1);
        assert.ok(isOff(premature));
        m.panel.update(first);
        if (lateFocus) m.panel.update(setActive(structuredClone(first), [A]));
        t.mock.timers.tick(5100);
        assert.ok(!btn(m.root, "stop").hidden && !isOff(btn(m.root, "stop")));
        assert.equal(m.doc.activeElement, btn(m.root, "stop"));
        assert.equal(calls(m, "broadcast_stop").length, 1);
        btn(m.root, "start").click();
        assert.equal(calls(m, "broadcast_start").length, 1);
        const ended = { ...first, broadcast_finished: 8 };
        m.panel.update(ended);
        finishStart?.();
        await new Promise(setImmediate);
        if (lateFocus) pick(m, A);
        const next = btn(m.root, "start");
        assert.ok(!next.hidden && !isOff(next));
        next.click();
        m.panel.update(ended);
        t.mock.timers.tick(5200);
        assert.equal(btn(m.root, "stop").textContent, "Cancel Broadcast");
        assert.ok(!btn(m.root, "stop").hidden && !isOff(btn(m.root, "stop")));
        premature.click();
        oldStop.click();
        btn(m.root, "start").click();
        assert.equal(calls(m, "broadcast_start").length, 2);
        assert.equal(calls(m, "broadcast_stop").length, 1);
        btn(m.root, "stop").click();
        await new Promise(setImmediate);
        assert.equal(calls(m, "broadcast_stop").length, 2);
        m.panel.update({ ...first, broadcast_finished: 9 });
        assert.ok(!isOff(btn(m.root, "start")));
      });
    });
  }
}

for (const order of ["early", "late"]) {
  test("a start rejected before dispatch does not need a Broadcast terminal snapshot " + order, async t => {
    const { m, raw } = await idle({ ok: true });
    t.after(() => m.panel.unmount());
    t.mock.timers.enable({ apis: ["setTimeout"] });
    let refuse, stopped;
    m.ipc.useFake({ state: raw.state, handlers: {
      broadcast_start: () => new Promise((_, reject) => { refuse = reject; }),
      broadcast_stop: () => new Promise(done => { stopped = done; }),
    } });
    pick(m, A);
    btn(m.root, "start").click();
    btn(m.root, "stop").click();
    if (order === "early") refuse({ message: "old request" });
    await new Promise(setImmediate);
    stopped();
    await new Promise(setImmediate);
    if (order === "late") refuse({ message: "old request" });
    await new Promise(setImmediate);
    t.mock.timers.tick(5100);
    assert.ok(!isOff(btn(m.root, "start")) && !btn(m.root, "start").hidden);
    assert.doesNotMatch(text(m.root), /old request|waiting for confirmation|not confirmed/);
    assert.equal(calls(m, "broadcast_start").length, 1);
    assert.equal(calls(m, "broadcast_stop").length, 1);
  });
}

for (const lateReply of [true, false]) {
  test("a later Broadcast is immediately stoppable after a missed idle snapshot " + lateReply, async t => {
    const { m, raw } = await idle({ ok: true });
    t.after(() => m.panel.unmount());
    t.mock.timers.enable({ apis: ["setTimeout"] });
    let complete;
    m.ipc.useFake({ state: raw.state, handlers: {
      broadcast_start() {},
      broadcast_stop: () => lateReply ? new Promise(ok => { complete = ok; }) : undefined,
    } });
    const initial = { ...raw.state, broadcast_finished: 7 };
    m.panel.update(initial);
    pick(m, A);
    btn(m.root, "start").click();
    await new Promise(setImmediate);
    m.panel.update(setActive(structuredClone(initial), [A]));
    btn(m.root, "stop").click();
    await new Promise(setImmediate);
    m.panel.update(setActive({ ...initial, broadcast_finished: 8 }, [C]));
    complete?.();
    await new Promise(setImmediate);
    t.mock.timers.tick(5500);
    assert.doesNotMatch(text(m.root), /Stop not confirmed|Stopping Broadcast|Stop requested/);
    assert.notEqual(row(m.root, A).getAttribute("data-status"), "removed");
    btn(m.root, "stop").click();
    await new Promise(setImmediate);
    assert.equal(calls(m, "broadcast_stop").length, 2);
    assert.equal(calls(m, "broadcast_start").length, 1);
  });
}

test("timed Broadcast warnings leave the notification queue when the request ends", async t => {
  const { m, raw } = await idle({ ok: true });
  t.after(() => m.panel.unmount());
  const messages = new Map([[1, "Unrelated"]]);
  let id = 1;
  m.ctx.notify = msg => { messages.set(++id, msg); return id; };
  m.ctx.dismiss_notice = n => messages.delete(n);
  t.mock.timers.enable({ apis: ["setTimeout"] });
  m.ipc.useFake({ state: raw.state, handlers: { broadcast_start() {}, broadcast_stop() {} } });
  pick(m, A);
  btn(m.root, "start").click();
  await new Promise(setImmediate);
  t.mock.timers.tick(5000);
  assert.match(messages.get(2), /Still waiting for confirmation/);
  btn(m.root, "stop").click();
  await new Promise(setImmediate);
  assert.ok(!messages.has(2));
  t.mock.timers.tick(5000);
  assert.match(messages.get(3), /Stop not confirmed/);
  m.panel.update({ ...raw.state, broadcast_finished: 1 });
  assert.deepEqual([...messages], [[1, "Unrelated"]]);
});

for (const active of [false, true]) {
  for (const readFailed of [false, true]) {
    test("Broadcast checks a missed stop once without issuing another command " + active + " " + readFailed, async t => {
      const { m, raw } = await idle({ ok: true });
      t.after(() => m.panel.unmount());
      t.mock.timers.enable({ apis: ["setTimeout"] });
      let reads = 0;
      m.ctx.state = { ...m.ctx.state, refresh: async () => {
        reads++;
        if (readFailed) throw new Error("private read error");
        m.panel.update({ ...raw.state, broadcast_finished: 1 });
      } };
      m.ipc.useFake({ state: raw.state, handlers: { broadcast_start() {}, broadcast_stop() {} } });
      pick(m, A);
      btn(m.root, "start").click();
      await new Promise(setImmediate);
      if (active) m.panel.update(setActive(structuredClone(raw.state), [A]));
      btn(m.root, "stop").click();
      await new Promise(setImmediate);
      t.mock.timers.tick(4900);
      assert.equal(reads, 0);
      btn(m.root, "stop").click();
      assert.equal(calls(m, "broadcast_stop").length, 1);
      t.mock.timers.tick(100);
      await new Promise(setImmediate);
      t.mock.timers.tick(30000);
      assert.equal(reads, 1);
      assert.doesNotMatch(text(m.root), /private read error/);
      if (readFailed) {
        assert.match(text(m.root), /Stop not confirmed/);
        assert.ok(!btn(m.root, "stop").hidden && !isOff(btn(m.root, "stop")));
      } else {
        assert.match(text(m.root), active ? /Broadcast ended/ : /Broadcast cancelled/);
        assert.ok(btn(m.root, "stop").hidden);
      }
      assert.equal(calls(m, "broadcast_start").length, 1);
      assert.equal(calls(m, "broadcast_stop").length, 1);
    });
  }
}

test("a missing Broadcast stop snapshot keeps an explicit retry after acknowledgement", async t => {
  const { m, raw } = await idle({ ok: true });
  t.after(() => m.panel.unmount());
  t.mock.timers.enable({ apis: ["setTimeout"] });
  m.ipc.useFake({ state: raw.state, handlers: { broadcast_start() {}, broadcast_stop() {} } });
  pick(m, A);
  btn(m.root, "start").click();
  btn(m.root, "stop").click();
  await new Promise(setImmediate);
  assert.ok(isOff(btn(m.root, "start")));
  t.mock.timers.tick(5000);
  assert.match(text(m.root), /Stop not confirmed/);
  const retry = btn(m.root, "stop");
  assert.ok(!retry.hidden && !isOff(retry));
  retry.click();
  retry.click();
  await new Promise(setImmediate);
  assert.equal(calls(m, "broadcast_stop").length, 2);
  m.panel.update({ ...raw.state, broadcast_finished: 1 });
  t.mock.timers.tick(5000);
  assert.ok(!isOff(btn(m.root, "start")));
  assert.doesNotMatch(text(m.root), /Stop not confirmed/);
});

test("Broadcast can cancel after a late rejection and a subsequent request", async t => {
  const { m, raw } = await idle({ ok: true });
  t.after(() => m.panel.unmount());
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let refuse;
  m.ipc.useFake({ state: raw.state, handlers: {
    broadcast_start: () => new Promise((_, fail) => { refuse = fail; }),
    broadcast_stop: () => undefined,
  } });
  pick(m, A);
  btn(m.root, "start").click();
  t.mock.timers.tick(5000);
  assert.equal(btn(m.root, "stop").hidden, false);
  refuse({ message: "Review the selected monitor" });
  await new Promise(setImmediate);
  t.mock.timers.tick(5000);
  assert.match(text(m.root), /Review the selected monitor/);
  assert.doesNotMatch(text(m.root), /Still waiting for confirmation/);
  assert.equal(btn(m.root, "stop").hidden, true);
  assert.ok(!isOff(btn(m.root, "start")));
  btn(m.root, "start").click();
  t.mock.timers.tick(5000);
  btn(m.root, "stop").click();
  await new Promise(setImmediate);
  assert.equal(calls(m, "broadcast_stop").length, 1);
  assert.equal(calls(m, "broadcast_start").length, 2);
  refuse({ message: "Too late" });
  await new Promise(setImmediate);
  assert.doesNotMatch(text(m.root), /Too late/);
});

for (const active of [false, true]) {
  test("Broadcast allows an explicit stop retry after a missing reply, active " + active, async t => {
    const { m, raw } = await idle({ ok: true });
    t.after(() => m.panel.unmount());
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const stops = [];
    m.ipc.useFake({ state: raw.state, handlers: {
      broadcast_start: () => undefined,
      broadcast_stop: () => new Promise((ok, fail) => stops.push({ ok, fail })),
    } });
    pick(m, A);
    btn(m.root, "start").click();
    await new Promise(setImmediate);
    if (active) m.panel.update(setActive(structuredClone(raw.state), [A]));
    const first = btn(m.root, "stop");
    first.click();
    first.click();
    assert.ok(isOff(btn(m.root, "stop")));
    t.mock.timers.tick(6000);
    assert.equal(stops.length, 1);
    const retry = btn(m.root, "stop");
    assert.ok(!retry.hidden && !isOff(retry));
    assert.match(text(m.root), /not confirmed/i);
    assert.doesNotMatch(text(m.root), /Still waiting for confirmation/);
    first.click();
    assert.equal(stops.length, 1);
    retry.click();
    retry.click();
    assert.equal(stops.length, 2);
    stops[0].fail({ message: "Earlier stop failed" });
    await new Promise(setImmediate);
    assert.ok(isOff(btn(m.root, "stop")));
    assert.doesNotMatch(text(m.root), /Earlier stop failed/);
    m.panel.update({ ...raw.state, broadcast_finished: 1 });
    stops[1].ok();
    await new Promise(setImmediate);
    t.mock.timers.tick(6000);
    assert.equal(btn(m.root, "stop").hidden, true);
    assert.doesNotMatch(text(m.root), /not confirmed|Still waiting|Earlier stop failed|Stop requested/);
    assert.equal(calls(m, "broadcast_start").length, 1);
    assert.equal(calls(m, "broadcast_stop").length, 2);
  });
}

test("Broadcast keeps the active stop and ignores a rejected start after confirmation", async t => {
  const { m, raw } = await idle({ ok: true });
  t.after(() => m.panel.unmount());
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let refuse;
  m.ipc.useFake({ state: raw.state, handlers: {
    broadcast_start: () => new Promise((_, fail) => { refuse = fail; }),
    broadcast_stop: () => undefined,
  } });
  pick(m, A);
  btn(m.root, "start").click();
  t.mock.timers.tick(5000);
  m.panel.update(setActive(structuredClone(raw.state), [A]));
  refuse({ message: "Outdated rejection" });
  await new Promise(setImmediate);
  t.mock.timers.tick(6000);
  assert.match(text(m.root), /Broadcasting to 1 computer/);
  assert.doesNotMatch(text(m.root), /Outdated rejection|Still waiting/);
  assert.equal(btn(m.root, "stop").textContent, "Stop Broadcast");
  assert.ok(!isOff(btn(m.root, "stop")));
  btn(m.root, "stop").click();
  assert.equal(calls(m, "broadcast_stop").length, 1);
});

test("a slow confirmation keeps Cancel available and cannot create a second broadcast", async t => {
  const { m, raw } = await idle({ ok: true });
  t.after(() => m.panel.unmount());
  t.mock.timers.enable({ apis: ["setTimeout"] });
  pick(m, A);
  btn(m.root, "start").click();
  await new Promise(setImmediate);
  t.mock.timers.tick(5000);
  assert.match(text(m.root), /Still waiting for confirmation/);
  const cancel = btn(m.root, "stop");
  assert.equal(cancel.hidden, false);
  assert.equal(cancel.textContent, "Cancel Broadcast");
  assert.ok(!isOff(cancel));
  btn(m.root, "start").click();
  assert.equal(calls(m, "broadcast_start").length, 1);
  cancel.click();
  await new Promise(setImmediate);
  m.panel.update({ ...raw.state, broadcast_finished: 1 });
  assert.equal(calls(m, "broadcast_stop").length, 1);
  assert.ok(!isOff(btn(m.root, "start")));
  assert.doesNotMatch(text(m.root), /Still waiting for confirmation/);
});

test("macOS permission changes gate Start without hiding Stop or losing the current selection", async t => {
  const { m, raw } = await idle({ ok: true });
  t.after(() => m.panel.unmount());
  const snapshot = structuredClone(raw.state);
  snapshot.backends = { session: "macos", caps: ["control_source"] };
  const perms = snapshot.os_permissions;
  perms.accessibility = "denied";
  perms.listen_events = "not_determined";
  m.panel.update(snapshot);
  pick(m, A);
  const why = () => m.root.querySelector('[data-role="start-why"]').textContent;
  assert.match(why(), /Accessibility and Input Monitoring/);
  btn(m.root, "start").click();
  assert.equal(calls(m, "broadcast_start").length, 0);
  perms.accessibility = "granted";
  m.panel.update(snapshot);
  assert.match(why(), /Allow Input Monitoring/);
  perms.listen_events = "granted";
  m.panel.update(snapshot);
  assert.ok(!isOff(btn(m.root, "start")));
  const previous = btn(m.root, "start");
  perms.accessibility = "denied";
  m.panel.update(snapshot);
  previous.click();
  btn(m.root, "start").click();
  assert.equal(calls(m, "broadcast_start").length, 0);
  assert.match(why(), /Allow Accessibility/);
  perms.accessibility = "granted";
  m.panel.update(snapshot);
  btn(m.root, "start").click();
  assert.equal(calls(m, "broadcast_start").length, 1);
  perms.listen_events = "denied";
  m.panel.update(setActive(snapshot, [A]));
  const stop = btn(m.root, "stop");
  assert.ok(!isOff(stop) && !stop.hidden);
  stop.click();
  assert.equal(calls(m, "broadcast_stop").length, 1);
});

test("Broadcast waits for an in-progress connection without calling it disconnected", async () => {
  const { m, raw } = await idle();
  const update = patch => {
    Object.assign(raw.state.peers[0], patch);
    m.panel.update(raw.state);
  };
  const description = () => text(row(m.root, A));
  const box = () => row(m.root, A).querySelector("input");
  update({ online: false, connecting: true });
  assert.match(description(), /Connecting…/);
  assert.doesNotMatch(description(), /Disconnected/);
  assert.equal(row(m.root, A).querySelector("select"), null, "hide the previous session’s monitors");
  assert.ok(box().hasAttribute("disabled"));
  update({ connecting: false });
  assert.match(description(), /Disconnected/);
  update({ connecting: true, pending_pair: true });
  assert.match(description(), /Finish pairing/);
  assert.equal(row(m.root, A).querySelector("select"), null);
  update({ online: true, pending_pair: false, connecting: false, session: "42" });
  assert.match(description(), /cannot receive Broadcast/);
  assert.ok(box().hasAttribute("disabled"));
  update({ caps: [...raw.state.peers[0].caps, "broadcast_target"] });
  assert.ok(!box().hasAttribute("disabled"));
  assert.ok(row(m.root, A).querySelector("select"));
  assert.equal(!!box().checked, false);
  assert.ok(isOff(btn(m.root, "start")));
  assert.equal(calls(m, "broadcast_start").length, 0);
  m.panel.unmount();
});
