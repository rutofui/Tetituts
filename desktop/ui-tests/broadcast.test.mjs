import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { UI_DIR, readRawFixtures, mountPanel, lib, Element } from "./harness.mjs";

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
  assert.match(start().textContent, /1 device/);
  m.panel.update(state);
  assert.ok(isOff(start()));
  m.panel.update({ ...state, backends:{session:"x11", caps:["control_source"]} });
  assert.ok(!isOff(start()));
  m.panel.unmount();
});

test("Broadcast reports physical verification separately from input capture", async () => {
  const { m, raw } = await idle();
  const badge = m.root.querySelector('[data-support="broadcast"]');
  assert.equal(badge.textContent, "Experimental");
  assert.equal(badge.getAttribute("aria-label"), "Experimental. Unverified on physical devices.");
  assert.equal(badge.getAttribute("tabindex"), "0");
  const cell = { os: "windows", role: "controller", route: "lan", status: "passed" };
  const state = { ...raw.state, backends: { session: "windows" } };
  m.panel.update({ ...state, support: [{ ...cell, feature: "capture" }] });
  assert.equal(badge.textContent, "Experimental");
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
  assert.ok(text(row(m.root, A)).includes("Allow broadcasting for this computer on Office PC"));
  peer.their_perms.broadcast = true;
  peer.their_perms.control = false;
  m.panel.update(raw.state);
  assert.ok(text(row(m.root, A)).includes("Allow control for this computer on Office PC"));
});

test("status berjalan: siap untuk anggota aktif, dikeluarkan bila hilang dari focus.members", async () => {
  const { m, raw } = await idle({ ok: true });
  pick(m, A); pick(m, C);
  btn(m.root, "start").click();
  await new Promise((r) => setTimeout(r, 0)); // ipc selesai
  // engine menerbitkan Broadcast dengan kedua anggota
  m.panel.update(setActive(structuredClone(raw.state), [{ peer: A, monitor: 0 }, { peer: C, monitor: 0 }]));
  assert.equal(row(m.root, A).getAttribute("data-status"), "ready");
  assert.ok(text(m.root).includes("Broadcasting to 2 devices"));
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
  assert.ok(text(m.root).includes("Broadcasting to 1 device")); // fixture masih memuat B yang sudah luring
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
  assert.match(why().textContent, /Select at least one available target device/);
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
  assert.match(why.textContent, /No monitors are detected on Office PC\. Deselect the device or reconnect its monitor/);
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
  assert.equal(btn(m.root, "start").textContent, "Start keyboard broadcast to 2 devices");
  btn(m.root, "start").click();
  await tick();
  btn(m.root, "start").click();
  assert.equal(calls(m, "broadcast_start").length, 1);
  assert.match(text(m.root), /Waiting for the devices/);
  assert.doesNotMatch(text(m.root), /Broadcasting to/);
  const next = setActive(structuredClone(raw.state), [{ peer: A, monitor: 1 }, { peer: C, monitor: 0 }]);
  next.focus.evicted = [C];
  next.focus.broadcast_mode = "keyboard";
  m.panel.update(next);
  assert.match(text(m.root), /Broadcasting to 1 device · Keyboard · 2 requested/);
  assert.match(review(), /Office PC · Monitor 3/);
  assert.ok(m.root.querySelector("[data-broadcast-live]"));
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
    assert.doesNotMatch(text(m.root), /Waiting for the devices/);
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
    assert.doesNotMatch(text(m.root), /Waiting for the devices/);
    assert.equal(calls(m, "broadcast_stop").length, 0);
    m.panel.unmount();
  }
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
