import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { UI_DIR, readRawFixtures, mountPanel, lib, Element } from "./harness.mjs";

const OFFER = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
const RECV = "b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2";
const PC = "3333333333333333333333333333333333333333333333333333333333333333";
const MAC = "2222222222222222222222222222222222222222222222222222222222222222";
const X = "4444444444444444444444444444444444444444444444444444444444444444";

const all = (el, out = []) => { out.push(el); for (const c of el.children) all(c, out); return out; };
const txt = (el) => all(el).map((e) => e.textContent).join(" ");
const buttons = (el, re) => el.querySelectorAll("button").filter((b) => re.test(b.textContent));
const one = (el, re) => { const b = buttons(el, re); assert.equal(b.length, 1, `tombol ${re}: ${b.length}`); return b[0]; };
const tick = () => new Promise((r) => setTimeout(r, 0));

/** State turunan dari fixture nyata; mut(state) mengubah salinan. */
function derive(mut) {
  const raw = readRawFixtures();
  const s = structuredClone(raw.state);
  mut?.(s);
  return { raw, s };
}
async function open(mut, over = {}, extra = {}) {
  const { raw, s } = derive(mut);
  // Backend palsu menjawab perintah tanpa handler dengan undefined (bukan belum_tersedia); panggilan tetap tercatat.
  // over[cmd](args): jawaban pengganti untuk perintah tertentu (mis. galat).
  const real = await lib("ipc");
  const ipc = {
    ...real,
    invoke: (c, a) => (over[c] ? (async () => over[c](a))() : real.invoke(c, a).catch((e) => { if (e.code === "belum_tersedia") return undefined; throw e; })),
  };
  const m = await mountPanel("transfer", { raw, ctx: { ipc, ...extra } });
  m.panel.update(s);
  m.s = s;
  return m;
}
const withTransfer = (state, extra = {}) => (s) => { s.transfers = [{ ...s.transfers[0], state, ...extra }]; };

test("tanpa akses __TAURI__ dan tanpa innerHTML", () => {
  const src = fs.readFileSync(path.join(UI_DIR, "panels/transfer.js"), "utf8");
  assert.ok(!/__TAURI__/.test(src));
  assert.ok(!/innerHTML/.test(src));
});

const variants = [
  [{ type: "offered" }, /Menunggu jawaban penerima/],
  [{ type: "accepted" }, /Tawaran diterima/],
  [{ type: "running" }, /Berjalan/],
  [{ type: "suspended" }, /Terputus, akan dilanjutkan/],
  [{ type: "verified" }, /Terverifikasi/],
  [{ type: "conflict", entries: ["a.txt"] }, /Nama sudah ada di tujuan/],
  [{ type: "failed", why: "disk penuh" }, /Gagal: alasan tidak dikenal/],
  [{ type: "cancelled" }, /Dibatalkan/],
  [{ type: "done", entries: [{ entry: "x", outcome: { type: "skipped" } }] }, /0 dari 1 item disimpan/],
];
for (const [st, re] of variants) {
  test(`render TransferState ${st.type}`, async () => {
    const m = await open(withTransfer(st));
    const li = m.root.querySelector(`[data-transfer="${OFFER}"]`);
    assert.match(txt(li), re);
    assert.equal(li.getAttribute("data-state"), st.type);
  });
}

test("arah, peer koneksi (lewat), nama, progres, laju, laju macet, tombol batal", async () => {
  const realNow = Date.now;
  let t = 1000;
  Date.now = () => t;
  try {
    const m = await open();
    const li = m.root.querySelector(`[data-transfer="${OFFER}"]`);
    const body = txt(li);
    assert.match(body, /Mengirim lewat PC Kantor/);
    assert.match(body, /laporan\.pdf dan 2 berkas lain/);
    assert.match(body, /50\.0 MB dari 150\.0 MB \(33%\)/);
    // laju dari dua snapshot berurutan
    t = 3000;
    const s2 = structuredClone(m.s);
    s2.transfers[0].done += 2 * 1024 * 1024;
    m.panel.update(s2);
    assert.match(txt(m.root.querySelector(`[data-transfer="${OFFER}"]`)), /1\.0 MB\/dtk/);
    // macet > 3 dtk tanpa kemajuan: laju lama tidak ditampilkan lagi
    t = 7000;
    m.panel.update(structuredClone(s2));
    assert.ok(!/\/dtk/.test(txt(m.root.querySelector(`[data-transfer="${OFFER}"]`))));
    const recv = txt(m.root.querySelector(`[data-transfer="${RECV}"]`));
    assert.match(recv, /Menerima lewat Mac Mini/);
    assert.ok(!/dari Mac Mini/.test(recv), recv);
    one(li, /^Batalkan transfer$/).click();
    await tick();
    assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "transfer_cancel"), [{ cmd: "transfer_cancel", args: { offer: OFFER } }]);
  } finally { Date.now = realNow; }
});

test("event tetituts://transfer memperbarui progres", async () => {
  const m = await open();
  m.ipc.emit("tetituts://transfer", { type: "transfer", offer: OFFER, done: 157286400, total: 157286400, state: { type: "verified" } });
  assert.match(txt(m.root.querySelector(`[data-transfer="${OFFER}"]`)), /Terverifikasi/);
});

test("pembatalan tanpa status palsu sampai backend berubah", async () => {
  const m = await open(withTransfer({ type: "running" }));
  one(m.root, /^Batalkan transfer$/).click();
  await tick();
  let body = txt(m.root);
  assert.ok(!/dibatalkan|selesai/i.test(body), body);
  assert.match(body, /Menunggu konfirmasi pembatalan/);
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = { type: "cancelled" };
  m.panel.update(s2);
  assert.match(txt(m.root), /Dibatalkan/);
});

test("tawaran masuk: Terima/Tolak memanggil transfer_answer; asal tidak ditebak", async () => {
  const m = await open((s) => { s.transfers = [{ ...s.transfers[1], state: { type: "offered" } }]; });
  assert.match(txt(m.root), /Menerima lewat Mac Mini.*Terima kiriman ini\?/);
  assert.ok(!/dari Mac Mini|Mac Mini menawarkan/.test(txt(m.root)), txt(m.root));
  assert.equal(buttons(m.root, /^Batalkan transfer$/).length, 0);
  one(m.root, /^Terima$/).click();
  one(m.root, /^Tolak$/).click();
  await tick();
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "transfer_answer").map((c) => c.args), [
    { offer: RECV, accept: true }, { offer: RECV, accept: false },
  ]);
  assert.ok(/^[0-9a-f]{32}$/.test(RECV));
});

test("tawaran baru mengabari panel lain sekali dan mendahului konflik serta kontrol kirim", async () => {
  const m = await open();
  const notices = [];
  m.ctx.notify = (message, opts) => notices.push({ message, opts });
  m.root.hidden = true;
  const s = structuredClone(m.s);
  const newOffer = { ...s.transfers[1], offer: "cc".repeat(16), label: "Daftar.pdf", state: { type: "offered" } };
  s.transfers.push(newOffer);
  m.panel.update(s);
  m.panel.update(structuredClone(s));
  assert.equal(notices.length, 1);
  assert.match(notices[0].message, /Mac Mini.*Daftar\.pdf/);
  assert.deepEqual(notices[0].opts, { panel: "transfer", label: "Lihat kiriman", offer: newOffer.offer });
  assert.ok(m.root.children[1].children[0].hasAttribute("data-transfers"));
  assert.equal(m.root.querySelector("[data-awaiting]").getAttribute("data-transfer"), newOffer.offer);
  m.root.hidden = false;
  s.transfers.push({ ...newOffer, offer: "dd".repeat(16) });
  m.panel.update(s);
  assert.equal(notices.length, 1);
});

test("Done: 'Selesai' hanya untuk entri published", async () => {
  const { raw } = derive();
  const st = raw.events.event_transfer.state;
  const m = await open(withTransfer(st));
  const rows = m.root.querySelectorAll("li[data-outcome]");
  assert.equal(rows.length, 3);
  const byEntry = Object.fromEntries(rows.map((r) => [r.getAttribute("data-entry"), r.textContent]));
  assert.match(byEntry["laporan.pdf"], /Selesai, disimpan sebagai laporan \(2\)\.pdf/);
  assert.match(byEntry["catatan.txt"], /Dilewati/);
  assert.match(byEntry["besar.iso"], /Gagal/);
  assert.equal(all(m.root).filter((e) => /selesai/i.test(e.textContent) && e.children.length === 0).length, 1);
  assert.match(txt(m.root), /1 dari 3 item disimpan/);
});

test("Done tanpa entri published tidak menampilkan 'selesai' sama sekali", async () => {
  const m = await open(withTransfer({ type: "done", entries: [{ entry: "a", outcome: { type: "failed" } }, { entry: "b", outcome: { type: "skipped" } }] }));
  assert.ok(!/selesai/i.test(txt(m.root)), txt(m.root));
});

test("status lain tidak pernah menampilkan 'selesai'", async () => {
  for (const [st] of variants.filter(([x]) => x.type !== "done")) {
    const m = await open(withTransfer(st, { done: 157286400 }));
    assert.ok(!/selesai/i.test(txt(m.root.querySelector(`[data-transfer="${OFFER}"]`))), st.type);
  }
});

test("entri pertama terbit lalu konflik, lalu hasil akhir parsial", async () => {
  const m = await open(withTransfer({ type: "conflict", entries: ["docs/laporan.txt"] }, { direction: "receive" }));
  assert.match(txt(m.root), /docs\/laporan\.txt/);
  assert.ok(!/selesai/i.test(txt(m.root)));
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = { type: "done", entries: [
    { entry: "ok.txt", outcome: { type: "published", renamed: null } },
    { entry: "docs/laporan.txt", outcome: { type: "skipped" } },
  ] };
  m.panel.update(s2);
  assert.match(txt(m.root), /1 dari 2 item disimpan/);
  assert.match(txt(m.root.querySelector('li[data-entry="ok.txt"]')), /Selesai/);
  assert.match(txt(m.root.querySelector('li[data-entry="docs/laporan.txt"]')), /Dilewati/);
});

test("konflik: transfer_resolve berbentuk arg_resolve_action.json; tanpa tebakan nama", async () => {
  const ex = readRawFixtures().events.arg_resolve_action;
  const m = await open(withTransfer({ type: "conflict", entries: [ex.entry, "b.txt", "c.txt"] }, { direction: "receive" }));
  const row = (e) => m.root.querySelector(`li[data-entry="${e}"]`);
  // rename tanpa nama ditolak
  one(row(ex.entry), /^Ganti nama$/).click();
  assert.match(txt(m.root), /Isi nama baru/);
  // terapkan sebelum semua dipilih: tidak memanggil
  one(m.root, /^Terapkan pilihan$/).click();
  await tick();
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "transfer_resolve").length, 0);
  const input = row(ex.entry).querySelector("input");
  assert.equal(input.value, "");
  input.value = ex.action.name;
  input.dispatch("input");
  one(row(ex.entry), /^Ganti nama$/).click();
  one(row("b.txt"), /^Lewati$/).click();
  one(row("c.txt"), /^Simpan lagi$/).click();
  one(m.root, /^Terapkan pilihan$/).click();
  await tick();
  const calls = m.ipc.calls().filter((c) => c.cmd === "transfer_resolve");
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0].args, { offer: OFFER, actions: [
    ex,
    { entry: "b.txt", action: { type: "skip" } },
    { entry: "c.txt", action: { type: "retry" } },
  ] });
});

test("rename dengan pemisah path ditolak", async () => {
  const m = await open(withTransfer({ type: "conflict", entries: ["a"] }, { direction: "receive" }));
  const input = m.root.querySelector('li[data-entry="a"]').querySelector("input");
  input.value = "../x";
  one(m.root, /^Ganti nama$/).click();
  assert.match(txt(m.root), /nama baru yang valid/);
});

// Bentuk data nyata TransferMgr::views(): `peer` = peer koneksi (di C pada relay B -> C: hub),
// kaki yang tersisa menerima TransferCancel{PeerGone} -> Failed{why:"peer_gone"}; hub: "relay_broken".
test("relay putus di C (peer = hub, why peer_gone): teks netral, tanpa tebakan asal/relay", async () => {
  const m = await open((s) => {
    s.me.controller = false;
    s.transfers = [{ ...s.transfers[1], peer: PC, state: { type: "offered" } }];
  });
  let body = txt(m.root);
  assert.match(body, /Menerima lewat PC Kantor/);
  assert.match(body, /Terima kiriman ini\?/);
  assert.ok(!/dari PC Kantor|PC Kantor menawarkan/.test(body), body);
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = { type: "failed", why: "peer_gone" };
  m.panel.update(s2);
  body = txt(m.root);
  assert.match(body, /Gagal: koneksi ke perangkat terputus/);
  assert.ok(!/peer_gone|relay/.test(body), body);
  assert.equal(buttons(m.root, /Batalkan transfer/).length, 0);
});

test("relay putus di hub (why relay_broken): teks Indonesia, tidak dapat dilanjutkan", async () => {
  const m = await open(withTransfer({ type: "failed", why: "relay_broken" }));
  const body = txt(m.root);
  assert.match(body, /Gagal: sambungan lewat pengendali terputus\. Transfer tidak bisa dilanjutkan\. Kirim ulang berkasnya/);
  assert.ok(!/relay_broken/.test(body));
});

test("kode why dikenal dipetakan ke teks Indonesia; kode tak dikenal tampil generik, bukan mentah", async () => {
  for (const [why, re] of [["no_answer", /tawaran tidak dijawab/], ["verify_failed", /verifikasi isi berkas gagal/], ["declined", /tawaran ditolak/],
    ["constructor", /Gagal: alasan tidak dikenal/], ["io error: Permission denied (os error 13)", /Gagal: alasan tidak dikenal/], [undefined, /Gagal: alasan tidak dikenal/]]) {
    const m = await open(withTransfer({ type: "failed", why }));
    const body = txt(m.root);
    assert.match(body, re, why);
    assert.ok(!/constructor|Permission denied|function/.test(body), body);
  }
});

test("origin/relay dari backend (kontrak aditif G3) dibaca bila ada", async () => {
  const m = await open((s) => {
    s.me.controller = false;
    s.transfers = [{ ...s.transfers[1], peer: PC, origin: { device: X, name: "Laptop B" }, relay: true, state: { type: "offered" } }];
  });
  assert.match(txt(m.root), /Menerima lewat PC Kantor dari Laptop B/);
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = { type: "failed", why: "peer_gone" };
  m.panel.update(s2);
  assert.match(txt(m.root), /Gagal: koneksi ke perangkat terputus\. Transfer lewat pengendali tidak bisa dilanjutkan\. Kirim ulang berkasnya/);
});

test("drop menampilkan nama berkas dan penerima, konfirmasi mengirim satu kali", async () => {
  const m = await open();
  assert.equal(m.drops.length, 1);
  assert.match(txt(m.root), /PC Kantor/);
  assert.match(txt(m.root), /Folder tujuan: Unduhan/);
  one(m.root.querySelector(`[data-zone="${PC}"]`), /^Pilih$/).click();
  await m.drops[0](["/tmp/a.txt", "/tmp/b.txt"]);
  assert.match(txt(m.root.querySelector("[data-send-review]")), /a\.txt.*b\.txt.*Kirim berkas ke PC Kantor/);
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "files_send").length, 0);
  const confirm = one(m.root, /^Kirim berkas ke PC Kantor$/);
  confirm.click();
  confirm.click();
  await tick();
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "files_send"), [{ cmd: "files_send", args: { peer: PC, paths: ["/tmp/a.txt", "/tmp/b.txt"] } }]);
  assert.match(txt(m.root), /Tawaran 2 item dikirim ke PC Kantor/);
});

test("zona drop menolak bila izin file mati (pengendali)", async () => {
  const m = await open((s) => { s.peers[1].online = true; });
  one(m.root.querySelector(`[data-zone="${MAC}"]`), /^Pilih$/).click();
  await m.drops[0](["/tmp/a.txt"]);
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "files_send").length, 0);
  assert.match(txt(m.root.querySelector(`[data-zone="${MAC}"]`)), /Mac Mini.*Izinkan komputer ini mengirim berkas ke Mac Mini/);
  assert.ok(m.root.querySelector('[data-action="send-files"]').getAttribute("aria-disabled") === "true");
});

test("zona drop di tujuan memakai roster; ditolak bila files_receive mati", async () => {
  const m = await open((s) => { s.me.controller = false; s.roster[0].files_receive = false; });
  assert.match(txt(m.root.querySelector(`[data-zone="${MAC}"]`)), /Mac Mini.*Tetituts/);
  await m.drops[0](["/tmp/a"]);
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "files_send").length, 0);
  assert.match(txt(m.root.querySelector(`[data-zone="${MAC}"]`)), /tidak menerima berkas/);
  const s2 = structuredClone(m.s);
  s2.roster[0].files_receive = true;
  m.panel.update(s2);
  one(m.root.querySelector(`[data-zone="${MAC}"]`), /^Pilih$/).click();
  one(m.root, /^Kirim berkas ke Mac Mini$/).click();
  await tick();
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "files_send").map((c) => c.args), [{ peer: MAC, paths: ["/tmp/a"] }]);
});

// tujuan terpilih hilang -> tidak pernah jatuh ke zona lain; minta pilih ulang.
test("tujuan terpilih hilang: drop tidak dikirim ke perangkat lain", async () => {
  const m = await open((s) => { const c = structuredClone(s.peers[0]); c.id = X; c.name = "Laptop X"; s.peers.push(c); });
  one(m.root.querySelector(`[data-zone="${X}"]`), /^Pilih$/).click();
  const s2 = structuredClone(m.s);
  s2.peers = s2.peers.filter((p) => p.id === PC); // tersisa satu zona
  m.panel.update(s2);
  assert.match(txt(m.root.querySelector("[data-drop-msg]")), /tidak lagi tersedia\. Pilih perangkat lain/);
  await m.drops[0](["/tmp/rahasia.pdf"]);
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "files_send").length, 0);
  assert.ok(m.root.querySelector('[data-action="send-files"]').getAttribute("aria-disabled") === "true");
  // Draf tetap ada, pengguna memilih ulang dan mengonfirmasi.
  one(m.root.querySelector(`[data-zone="${PC}"]`), /^Pilih$/).click();
  one(m.root, /^Kirim berkas ke PC Kantor$/).click();
  await tick();
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "files_send").map((c) => c.args), [{ peer: PC, paths: ["/tmp/rahasia.pdf"] }]);
});

test("drop dari panel lain membuka tinjauan, satu tujuan pun tidak mengirim bila dibatalkan", async () => {
  const m = await open((s) => { s.peers = s.peers.filter((p) => p.id === PC); });
  m.root.hidden = true;
  m.ctx.show = (panel) => { assert.equal(panel, "transfer"); m.root.hidden = false; };
  await m.drops[0](["/tmp/a"]);
  assert.equal(m.root.hidden, false);
  const review = m.root.querySelector("[data-send-review]");
  assert.equal(review.hidden, false);
  one(m.root.querySelector(`[data-zone="${PC}"]`), /^Pilih$/).click();
  one(review, /^Batalkan kiriman$/).click();
  assert.equal(review.hidden, true);
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "files_send").length, 0);
});

test("pemilih berkas, pembatalan pemilih, dan kegagalan kirim mempertahankan draf", async () => {
  let choices = ["C:\\Dokumen\\tugas.txt"];
  let sent;
  const m = await open(undefined, {
    pick_send_files: () => choices,
    files_send: (args) => { sent = args; throw Error("Koneksi terputus"); },
  });
  const picker = m.root.querySelector('[data-action="pick-files"]');
  picker.click();
  await tick();
  const review = m.root.querySelector("[data-send-review]");
  assert.equal(review.hidden, false);
  assert.match(txt(review), /tugas\.txt/);
  choices = [];
  picker.click();
  await tick();
  assert.match(txt(review), /tugas\.txt/);
  one(m.root.querySelector(`[data-zone="${PC}"]`), /^Pilih$/).click();
  one(review, /^Kirim berkas ke PC Kantor$/).click();
  await tick();
  assert.deepEqual(sent, { peer: PC, paths: ["C:\\Dokumen\\tugas.txt"] });
  assert.match(txt(m.root), /Gagal mengirim ke PC Kantor.*Koneksi terputus/);
  assert.equal(review.hidden, false);
});

test("pemilih yang selesai saat panel lain aktif menyimpan draf tanpa memindah halaman", async () => {
  let done;
  const m = await open(undefined, { pick_send_files: () => new Promise((resolve) => { done = resolve; }) });
  const notices = [];
  m.ctx.show = () => assert.fail("pemilih tidak boleh mengambil fokus dari panel lain");
  m.ctx.notify = (message, opts) => notices.push(opts);
  m.root.querySelector('[data-action="pick-files"]').click();
  m.root.hidden = true;
  done(["/tmp/tugas.txt"]);
  await tick();
  assert.deepEqual(notices, [{ panel: "transfer", label: "Tinjau berkas", review: true }]);
  assert.match(txt(m.root.querySelector("[data-send-review]")), /tugas\.txt/);
});

// roster tujuan memuat pengendali -> pengendali tampil sebagai zona drop.
test("tujuan -> hub: entri pengendali di roster tampil dan menerima drop", async () => {
  const m = await open((s) => {
    s.me.controller = false;
    s.roster = [{ id: PC, name: "PC Kantor", files_receive: true, receive_label: "Unduhan" }, ...s.roster];
  });
  one(m.root.querySelector(`[data-zone="${PC}"]`), /^Pilih$/).click();
  await m.drops[0](["/tmp/a"]);
  one(m.root, /^Kirim berkas ke PC Kantor$/).click();
  await tick();
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "files_send").map((c) => c.args), [{ peer: PC, paths: ["/tmp/a"] }]);
});

// harness tidak punya fokus; tes ini memberi Element.focus + document.activeElement minimal.
test("fokus dan isi input konflik bertahan saat snapshot transfer lain; wilayah aria-live tetap", async () => {
  const had = Object.hasOwn(Element.prototype, "focus");
  Element.prototype.focus = function () { this.ownerDocument.activeElement = this; };
  try {
    const m = await open((s) => { s.transfers = [s.transfers[0], { ...s.transfers[1] }]; });
    const liveBefore = ["[data-drop-msg]", "[data-announce]", "[data-clip-status]", "[data-clip-msg]"].map((q) => m.root.querySelector(q));
    const input = m.root.querySelector('li[data-entry="foto/a.jpg"]').querySelector("input");
    input.focus();
    input.value = "ba";
    input.dispatch("input");
    for (let i = 1; i <= 3; i++) {
      const s2 = structuredClone(m.s);
      s2.transfers[0].done += i * 1000;
      m.panel.update(s2);
    }
    const now = m.doc.activeElement;
    assert.ok(all(m.root).includes(now), "elemen berfokus harus tetap di dalam panel");
    assert.equal(now.getAttribute("aria-label"), "Nama baru untuk foto/a.jpg");
    assert.equal(now.value, "ba");
    // fokus tombol: setelah klik "Lewati" fokus tetap di tombol setara
    const skip = one(m.root.querySelector('li[data-entry="foto/a.jpg"]'), /^Lewati$/);
    skip.focus();
    skip.click();
    assert.ok(all(m.root).includes(m.doc.activeElement));
    assert.equal(m.doc.activeElement.textContent, "Lewati");
    const liveAfter = ["[data-drop-msg]", "[data-announce]", "[data-clip-status]", "[data-clip-msg]"].map((q) => m.root.querySelector(q));
    liveBefore.forEach((e, i) => assert.ok(liveAfter[i] === e, `wilayah live ${i} dibuat ulang`));
    assert.equal(m.root.querySelector("[data-announce]").getAttribute("aria-live"), "polite");
  } finally { if (!had) delete Element.prototype.focus; }
});

test("perubahan status diumumkan lewat satu wilayah aria-live yang tetap", async () => {
  const m = await open(withTransfer({ type: "running" }));
  const ann = m.root.querySelector("[data-announce]");
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = { type: "failed", why: "no_space" };
  m.panel.update(s2);
  assert.ok(m.root.querySelector("[data-announce]") === ann);
  assert.match(ann.textContent, /Gagal: ruang disk tidak cukup/);
});

test("drop tanpa tujuan jelas diminta memilih; unmount melepas drop dan event", async () => {
  const m = await open();
  await m.drops[0](["/tmp/a"]);
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "files_send").length, 0);
  assert.match(m.root.querySelector("[data-drop-msg]").textContent, /Pilih perangkat tujuan/);
  m.panel.unmount();
  assert.equal(m.drops.length, 0);
});

test("clipboard: jeda, status, dan teks Indonesia", async () => {
  const m = await open((s) => { s.clipboard = { paused: false, status: "receiving" }; });
  assert.match(txt(m.root.querySelector("[data-clip-status]")), /Menyiapkan berkas\. Papan klip lokal masih bisa dipakai/);
  one(m.root, /^Jeda sinkronisasi$/).click();
  await tick();
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "clipboard_pause").map((c) => c.args), [{ on: true }]);
  const s2 = structuredClone(m.s);
  s2.clipboard = { paused: false, status: "applied" };
  m.panel.update(s2);
  assert.match(txt(m.root.querySelector("[data-clip-status]")), /Siap ditempel/);
  s2.clipboard = { paused: true, status: "idle" };
  m.panel.update(s2);
  assert.match(txt(m.root.querySelector("[data-clip-status]")), /dijeda/);
  one(m.root, /^Lanjutkan sinkronisasi$/).click();
  await tick();
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "clipboard_pause").at(-1).args, { on: false });
});

test("clipboard: asal dan penerima ditampilkan bila backend menyertakan (alur B -> C)", async () => {
  const m = await open((s) => { s.clipboard = { paused: false, status: "applied", origin: { device: X, name: "Laptop B" }, recipient: { device: PC, name: "PC C" } }; });
  assert.match(txt(m.root.querySelector("[data-clip-route]")), /Asal: Laptop B\. Penerima: PC C/);
});

test("kirim clipboard saat Broadcast aktif: clipboard_send tanpa broadcast_stop", async () => {
  const m = await open();
  assert.equal(m.s.focus.mode, "broadcast");
  one(m.root, /^Kirim ke PC Kantor$/).click();
  await tick();
  const cmds = m.ipc.calls().map((c) => c.cmd);
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "clipboard_send").map((c) => c.args), [{ peer: PC }]);
  assert.ok(!cmds.includes("broadcast_stop"));
  assert.doesNotMatch(txt(m.root.querySelector("[data-clip-msg]")), /dikirim/i);
  // perangkat dengan izin clipboard mati: tidak memanggil
  one(m.root, /^Kirim ke Mac Mini$/).click();
  await tick();
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "clipboard_send").length, 1);
});

test("papan klip dijeda mengunci tombol kirim meski izin tujuan lengkap", async () => {
  const m = await open((s) => { s.clipboard.paused = true; });
  const b = one(m.root, /^Kirim ke PC Kantor$/);
  assert.equal(b.getAttribute("aria-disabled"), "true");
  assert.ok(!b.hasAttribute("disabled"));
  assert.match(b.getAttribute("aria-label"), /dijeda/);
  b.click();
  await tick();
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "clipboard_send").length, 0);
});

// gerbang = my_perms.clip_read && their_perms.clip_write (dest_leg_ok, src/clip_sync.rs).
test("clipboard: tombol kirim mengikuti izin backend (clip_read saya + clip_write lawan)", async () => {
  const m = await open((s) => { const p = s.peers[0]; p.my_perms.clip_write = false; p.my_perms.clip_read = true; p.their_perms.clip_write = true; });
  const b = one(m.root, /^Kirim ke PC Kantor$/);
  assert.equal(b.getAttribute("aria-disabled"), null);
  b.click();
  await tick();
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "clipboard_send").map((c) => c.args), [{ peer: PC }]);
  for (const [read, write] of [[false, true], [true, false]]) {
    const m2 = await open((s) => { const p = s.peers[0]; p.my_perms.clip_write = true; p.their_perms.clip_read = true; p.my_perms.clip_read = read; p.their_perms.clip_write = write; });
    const b2 = one(m2.root, /^Kirim ke PC Kantor$/);
    assert.equal(b2.getAttribute("aria-disabled"), "true", `read=${read} write=${write}`);
    b2.click();
    await tick();
    assert.equal(m2.ipc.calls().filter((c) => c.cmd === "clipboard_send").length, 0);
  }
});

test("tujuan: tidak ada tombol kirim clipboard eksplisit", async () => {
  const m = await open((s) => { s.me.controller = false; });
  assert.equal(buttons(m.root, /^Kirim ke /).length, 0);
  assert.equal(buttons(m.root, /Jeda sinkronisasi/).length, 1);
});

// ---------------------------------------------------------------- Perbaikan 2 (review ulang 1: N-1..N-6)

/** Fokus tiruan: menolak elemen `disabled` (seperti browser), mencatat opsi focus(), dan memberi
 * selectionStart/End + setSelectionRange. Dipasang hanya selama fn berjalan. */
async function withFocus(fn) {
  const opts = [];
  const P = Element.prototype;
  P.focus = function (o) { if (this.hasAttribute("disabled")) return; opts.push(o); this.ownerDocument.activeElement = this; };
  P.setSelectionRange = function (a, b) { this.selectionStart = a; this.selectionEnd = b; };
  try { await fn(opts); } finally { delete P.focus; delete P.setSelectionRange; }
}
const fkEl = (m, fk) => m.root.querySelectorAll("[data-fk]").find((e) => e.getAttribute("data-fk") === fk);

test("N-1: snapshot yang hanya mengubah done memakai ulang tombol, zona, clipboard; progres diperbarui di tempat", async () => {
  const m = await open((s) => { s.transfers = [s.transfers[0], { ...s.transfers[0], offer: RECV, label: "kedua" }]; });
  const keys = [`t:${OFFER}|cancel`, `t:${RECV}|cancel`, `t:${OFFER}`, `z:${PC}|pick`, "c|pause", `c|send|${PC}`];
  const before = keys.map((k) => fkEl(m, k));
  before.forEach((e, i) => assert.ok(e, `elemen ${keys[i]} ada`));
  const card = m.root.querySelector(`[data-transfer="${OFFER}"]`);
  const prog = card.querySelector("progress");
  const line = card.querySelector("[data-progress]");
  const oldLine = line.textContent;
  for (let i = 1; i <= 2; i++) {
    const s2 = structuredClone(m.s);
    s2.transfers[0].done += i * 10 * 1024 * 1024;
    m.panel.update(s2);
  }
  keys.forEach((k, i) => assert.ok(fkEl(m, k) === before[i], `${k} dibangun ulang`));
  assert.ok(card.querySelector("progress") === prog && card.querySelector("[data-progress]") === line);
  assert.equal(prog.getAttribute("value"), String(m.s.transfers[0].done + 20 * 1024 * 1024));
  assert.notEqual(line.textContent, oldLine);
  assert.match(line.textContent, /70\.0 MB dari 150\.0 MB/);
  // perubahan status tetap membangun ulang kartu itu saja
  const s3 = structuredClone(m.s);
  s3.transfers[1].state = { type: "suspended" };
  m.panel.update(s3);
  assert.ok(fkEl(m, `t:${OFFER}|cancel`) === before[0], "kartu lain tetap");
  assert.match(txt(m.root.querySelector(`[data-transfer="${RECV}"]`)), /Terputus/);
  m.panel.unmount();
});

test("N-4a/N-2: Terima -> accepted, fokus pindah ke kartu transfer; focus() memakai preventScroll", async () => {
  await withFocus(async (opts) => {
    const m = await open((s) => { s.transfers = [{ ...s.transfers[1], state: { type: "offered" } }]; });
    one(m.root, /^Terima$/).focus();
    opts.length = 0;
    const s2 = structuredClone(m.s);
    s2.transfers[0].state = { type: "accepted" };
    m.panel.update(s2);
    const a = m.doc.activeElement;
    assert.ok(all(m.root).includes(a), "fokus harus tetap di dalam panel");
    assert.equal(a.getAttribute("data-transfer"), RECV);
    assert.ok(opts.length >= 1 && opts.every((o) => o?.preventScroll === true), JSON.stringify(opts));
  });
});

test("N-4b: kursor input konflik pulih saat kartunya dibangun ulang", async () => {
  await withFocus(async () => {
    const m = await open(withTransfer({ type: "conflict", entries: ["a.txt", "b.txt"] }, { direction: "receive" }));
    const input = m.root.querySelector('li[data-entry="a.txt"]').querySelector("input");
    input.focus();
    input.value = "namabaru";
    input.dispatch("input");
    input.setSelectionRange(3, 5);
    const s2 = structuredClone(m.s);
    s2.transfers[0].state.entries.push("c.txt"); // kartu berubah -> dibangun ulang
    m.panel.update(s2);
    const a = m.doc.activeElement;
    assert.ok(a !== input, "kartu harus dibangun ulang");
    assert.ok(all(m.root).includes(a));
    assert.equal(a.getAttribute("aria-label"), "Nama baru untuk a.txt");
    assert.equal(a.value, "namabaru");
    assert.equal(`${a.selectionStart},${a.selectionEnd}`, "3,5");
  });
});

test("N-4c: transfer_cancel gagal -> bendera batal dibersihkan, tombol muncul lagi, galat tampil", async () => {
  let n = 0;
  const m = await open(withTransfer({ type: "running" }), { transfer_cancel: () => { n++; throw new Error("koneksi putus"); } });
  one(m.root, /^Batalkan transfer$/).click();
  await tick();
  const card = m.root.querySelector(`[data-transfer="${OFFER}"]`);
  assert.equal(n, 1);
  assert.ok(!/Menunggu konfirmasi pembatalan/.test(txt(m.root)), txt(m.root));
  assert.match(txt(card), /Gagal: koneksi putus/);
  one(card, /^Batalkan transfer$/).click();
  await tick();
  assert.equal(n, 2);
});

test("N-4c: klik batal ganda sebelum backend menjawab hanya mengirim satu transfer_cancel", async () => {
  let n = 0;
  const m = await open(withTransfer({ type: "running" }), { transfer_cancel: () => { n++; } });
  const b = one(m.root, /^Batalkan transfer$/);
  b.click();
  b.click();
  assert.match(txt(m.root), /Menunggu konfirmasi pembatalan/);
  await tick();
  assert.equal(n, 1);
});

test("N-5: laju macet hilang lewat timer tanpa snapshot kedua", async () => {
  const realNow = Date.now, realST = globalThis.setTimeout, realCT = globalThis.clearTimeout;
  let t = 1000;
  Date.now = () => t;
  const timers = new Map();
  let id = 0;
  try {
    const m = await open(withTransfer({ type: "running" }));
    globalThis.setTimeout = (fn, ms) => { timers.set(++id, { fn, ms }); return id; };
    globalThis.clearTimeout = (i) => { timers.delete(i); };
    t = 2000;
    const s2 = structuredClone(m.s);
    s2.transfers[0].done += 1024 * 1024;
    m.panel.update(s2);
    const card = () => txt(m.root.querySelector(`[data-transfer="${OFFER}"]`));
    assert.match(card(), /1\.0 MB\/dtk/);
    assert.equal(timers.size, 1);
    const [{ fn, ms }] = timers.values();
    assert.ok(ms > 3000 && ms <= 3001, String(ms));
    t += ms;
    timers.clear();
    fn(); // hanya timer; tidak ada update
    assert.ok(!/\/dtk/.test(card()), card());
    assert.equal(timers.size, 0, "tanpa laju tampil tidak ada timer lagi");
    m.panel.unmount();
  } finally { Date.now = realNow; globalThis.setTimeout = realST; globalThis.clearTimeout = realCT; }
});

test("N-6: asal dibandingkan lewat device, bukan nama", async () => {
  const mk = (origin) => (s) => { s.me.controller = false; s.transfers = [{ ...s.transfers[1], peer: PC, origin, state: { type: "running" } }]; };
  let m = await open(mk({ device: PC, name: "PC Kantor" }));
  assert.match(txt(m.root), /Menerima dari PC Kantor: foto/);
  // perangkat lain bernama sama: tetap "lewat ... dari ..."
  m = await open(mk({ device: X, name: "PC Kantor" }));
  assert.match(txt(m.root), /Menerima lewat PC Kantor dari PC Kantor: foto/);
});

test("N-6: pengumuman yang sama berturut-turut tetap diumumkan ulang", async () => {
  const m = await open(withTransfer({ type: "conflict", entries: ["a.txt"] }, { direction: "receive" }));
  const ann = m.root.querySelector("[data-announce]");
  one(m.root, /^Terapkan pilihan$/).click();
  const t1 = ann.textContent;
  one(m.root, /^Terapkan pilihan$/).click();
  const t2 = ann.textContent;
  assert.match(t1, /Pilih tindakan untuk setiap nama yang bentrok/);
  assert.notEqual(t1, t2);
  assert.equal(t1.trim(), t2.trim());
  const drop = m.root.querySelector("[data-drop-msg]");
  await m.drops[0](["/tmp/a"]);
  const d1 = drop.textContent;
  await m.drops[0](["/tmp/a"]);
  assert.match(d1, /Pilih perangkat tujuan/);
  assert.notEqual(drop.textContent, d1);
  assert.equal(drop.textContent.trim(), d1.trim());
});

// ---------------------------------------------------------------- Perbaikan 3 (review ulang 2: R2-1..R2-3)

/** withFocus + pelepasan fokus seperti DOM sungguhan: replaceChildren melepas semua anak lama (juga
 * yang langsung dipasang lagi), jadi bila node berfokus ada di dalamnya, fokus pindah ke body. */
async function withDetachFocus(fn) {
  const P = Element.prototype;
  const orig = P.replaceChildren;
  const within = (n, r) => { for (; n; n = n.parent) if (n === r) return true; return false; };
  P.replaceChildren = function (...cs) {
    const d = this.ownerDocument;
    if (d?.activeElement && this.children.some((c) => within(d.activeElement, c))) d.activeElement = d.querySelector("body");
    return orig.apply(this, cs);
  };
  try { await withFocus(fn); } finally { P.replaceChildren = orig; }
}
const extra = (offer, direction = "send") => ({ offer, peer: PC, direction, label: "video", done: 0, total: 10, state: { type: "offered" } });

test("R2-1: fokus/isi input konflik bertahan saat daftar transfer bertambah, berkurang, berubah urutan, di-unshift", async () => {
  await withDetachFocus(async () => {
    const m = await open();
    const input = fkEl(m, `t:${RECV}|name|foto/a.jpg`);
    input.focus();
    input.value = "ba";
    input.dispatch("input");
    input.setSelectionRange(1, 1);
    let s = structuredClone(m.s);
    const step = (what, mut) => {
      s = structuredClone(s);
      mut(s.transfers);
      m.panel.update(s);
      assert.ok(m.doc.activeElement === input, `${what}: fokus hilang ke ${m.doc.activeElement?.tagName}`);
      assert.equal(input.value, "ba", what);
      assert.equal(`${input.selectionStart},${input.selectionEnd}`, "1,1", what);
    };
    step("tambah", (l) => l.push(extra("c3".repeat(16), "receive")));
    step("hapus", (l) => l.splice(l.findIndex((t) => t.offer === OFFER), 1));
    step("urut ulang", (l) => l.reverse());
    step("unshift", (l) => l.unshift(extra("d4".repeat(16))));
  });
});

test("R2-1: tombol Batalkan berfokus tetap berfokus saat transfer baru di-unshift", async () => {
  await withDetachFocus(async () => {
    const m = await open();
    const c = fkEl(m, `t:${OFFER}|cancel`);
    c.focus();
    const s2 = structuredClone(m.s);
    s2.transfers.unshift(extra("c3".repeat(16)));
    m.panel.update(s2);
    assert.ok(m.doc.activeElement === c, `fokus di ${m.doc.activeElement?.tagName}`);
  });
});

test("R2-2a: klik zona -> tombol menandai perangkat terpilih", async () => {
  const m = await open();
  fkEl(m, `z:${PC}|pick`).click();
  const b = fkEl(m, `z:${PC}|pick`);
  assert.equal(b.getAttribute("aria-pressed"), "true");
  assert.equal(b.textContent, "Terpilih");
  // Nama aksesibel memuat teks yang terlihat (WCAG 2.5.3).
  assert.equal(b.getAttribute("aria-label"), "Terpilih: PC Kantor");
  assert.equal(fkEl(m, `z:${MAC}|pick`).getAttribute("aria-label"), "Pilih: Mac Mini");
  assert.equal(fkEl(m, `z:${MAC}|pick`).getAttribute("aria-pressed"), "false");
});

test("R2-2b: transfer_answer gagal -> galat tampil di kartu ([data-note])", async () => {
  const m = await open((s) => { s.transfers = [{ ...s.transfers[1], state: { type: "offered" } }]; }, { transfer_answer: () => { throw new Error("ditolak backend"); } });
  one(m.root, /^Terima$/).click();
  await tick();
  const note = m.root.querySelector(`[data-transfer="${RECV}"]`).querySelector("[data-note]");
  assert.ok(note, "data-note tidak ada di kartu");
  assert.match(note.textContent, /Gagal: ditolak backend/);
});

test("R2-2c: nama peer berubah -> teks kartu, zona, dan tombol clipboard ikut berubah", async () => {
  const m = await open();
  const s2 = structuredClone(m.s);
  s2.peers.find((p) => p.id === PC).name = "PC Rumah";
  m.panel.update(s2);
  assert.match(txt(m.root.querySelector(`[data-transfer="${OFFER}"]`)), /Mengirim lewat PC Rumah/);
  assert.match(txt(m.root.querySelector(`[data-zone="${PC}"]`)), /PC Rumah/);
  assert.equal(fkEl(m, `c|send|${PC}`).textContent, "Kirim ke PC Rumah");
});

test("R2-2d: their_perms.clip_write / online berubah -> aria-disabled tombol clipboard ikut berubah", async () => {
  const m = await open();
  assert.equal(fkEl(m, `c|send|${PC}`).getAttribute("aria-disabled"), null);
  const s2 = structuredClone(m.s);
  s2.peers.find((p) => p.id === PC).their_perms.clip_write = false;
  m.panel.update(s2);
  assert.equal(fkEl(m, `c|send|${PC}`).getAttribute("aria-disabled"), "true", "clip_write");
  m.panel.update(m.s);
  assert.equal(fkEl(m, `c|send|${PC}`).getAttribute("aria-disabled"), null);
  const s3 = structuredClone(m.s);
  s3.peers.find((p) => p.id === PC).online = false;
  m.panel.update(s3);
  assert.equal(fkEl(m, `c|send|${PC}`).getAttribute("aria-disabled"), "true", "online");
});

test("R2-2f: unmount saat laju tampil -> timer dibersihkan, root tetap kosong", async () => {
  const realNow = Date.now, realST = globalThis.setTimeout, realCT = globalThis.clearTimeout;
  let t = 1000;
  Date.now = () => t;
  const timers = new Map();
  let id = 0;
  try {
    const m = await open(withTransfer({ type: "running" }));
    globalThis.setTimeout = (fn, ms) => { timers.set(++id, { fn, ms }); return id; };
    globalThis.clearTimeout = (i) => { timers.delete(i); };
    t = 2000;
    const s2 = structuredClone(m.s);
    s2.transfers[0].done += 1024 * 1024;
    m.panel.update(s2);
    assert.equal(timers.size, 1);
    m.panel.unmount();
    const left = [...timers.values()];
    t += 10000;
    for (const { fn } of left) fn();
    assert.equal(left.length, 0, "timer tersisa setelah unmount");
    assert.equal(m.root.children.length, 0, "panel muncul lagi setelah unmount");
  } finally { Date.now = realNow; globalThis.setTimeout = realST; globalThis.clearTimeout = realCT; }
});

test("R2-3: klik ganda 'Terapkan pilihan' sebelum backend menjawab hanya mengirim satu transfer_resolve", async () => {
  let n = 0;
  const m = await open(withTransfer({ type: "conflict", entries: ["a.txt"] }, { direction: "receive" }), { transfer_resolve: () => { n++; } });
  one(m.root, /^Lewati$/).click();
  const b = one(m.root, /^Terapkan pilihan$/);
  b.click();
  b.click();
  await tick();
  assert.equal(n, 1);
  // Balasan IPC saja tidak melepas kunci (hasil datang lewat snapshot): klik ulang tidak terkirim.
  one(m.root, /^Terapkan pilihan$/).click();
  await tick();
  assert.equal(n, 1);
  // Konflik berubah menurut engine: kunci dilepas, kirim ulang diizinkan.
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = { type: "conflict", entries: ["a.txt", "b.txt"] };
  m.panel.update(s2);
  one(m.root, /^Lewati semua$/).click();
  one(m.root, /^Terapkan pilihan$/).click();
  await tick();
  assert.equal(n, 2);
  m.panel.unmount();
});

// ---------------------------------------------------------------- WS-40/S3 (tiket K-19, review-WS-52-ulang-3 N3-1..N3-3)

test("N3-1: transfer_resolve yang selesai setelah unmount tidak memasang panel atau timer lagi", async () => {
  let release;
  const m = await open(withTransfer({ type: "conflict", entries: ["a.txt"] }, { direction: "receive" }), { transfer_resolve: () => new Promise((r) => { release = r; }) });
  one(m.root, /^Lewati$/).click();
  one(m.root, /^Terapkan pilihan$/).click();
  assert.ok(release, "transfer_resolve tertunda");
  m.panel.unmount();
  const realST = globalThis.setTimeout;
  let armed = 0;
  globalThis.setTimeout = (fn, ms, ...a) => { if (ms > 0) armed++; return realST(fn, ms, ...a); };
  try {
    release();
    await tick();
    m.panel.update(m.s);
    await tick();
  } finally { globalThis.setTimeout = realST; }
  assert.ok(m.root.children.length === 0, "panel muncul lagi setelah unmount");
  assert.ok(armed === 0, `timer baru setelah unmount: ${armed}`);
});

test("N3-2: fokus di luar panel (data-fk sama) tidak ditarik ke panel transfer", async () => {
  const m = await open(withTransfer({ type: "conflict", entries: ["a.txt"] }, { direction: "receive" }));
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); };
  try {
    const doc = m.root.ownerDocument;
    const outside = new Element("button", doc);
    outside.setAttribute("data-fk", `t:${OFFER}|apply`);
    doc.activeElement = outside;
    m.panel.update(m.s);
    assert.ok(focused.length === 0, "panel merebut fokus dari luar");
  } finally { delete Element.prototype.focus; }
});

test("N3-3: 'Terapkan pilihan' ber-aria-busy dan aria-disabled selama menunggu backend, lalu normal", async () => {
  let release;
  const m = await open(withTransfer({ type: "conflict", entries: ["a.txt"] }, { direction: "receive" }), { transfer_resolve: () => new Promise((r) => { release = r; }) });
  one(m.root, /^Lewati$/).click();
  const idle = one(m.root, /^Terapkan pilihan$/);
  assert.ok(idle.getAttribute("aria-busy") === null && idle.getAttribute("aria-disabled") === null);
  idle.click();
  const busy = one(m.root, /^Terapkan pilihan$/);
  assert.ok(busy.getAttribute("aria-busy") === "true" && busy.getAttribute("aria-disabled") === "true");
  assert.ok(!busy.hasAttribute("disabled"), "tidak boleh disabled: fokus jatuh ke body");
  release();
  await tick();
  // Balasan IPC belum berarti hasil: tetap sibuk sampai engine mengubah konflik.
  const waiting = one(m.root, /^Terapkan pilihan$/);
  assert.ok(waiting.getAttribute("aria-busy") === "true");
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = { type: "conflict", entries: ["b.txt"] };
  m.panel.update(s2);
  one(m.root, /^Lewati$/).click();
  const done = one(m.root, /^Terapkan pilihan$/);
  assert.ok(done.getAttribute("aria-busy") === null && done.getAttribute("aria-disabled") === null);
  m.panel.unmount();
});

test("fokus keyboard bertahan ketika pengiriman diproses dan pemilih dibatalkan", async () => {
  await withFocus(async () => {
    let finish;
    const wait = () => new Promise(resolve => { finish = resolve; });
    const m = await open(undefined, { files_send: wait, pick_send_files: wait });
    const pick = fkEl(m, "send|pick");
    pick.focus();
    pick.click();
    assert.ok(!pick.hasAttribute("disabled"));
    finish([]); await tick();
    assert.equal(m.root.ownerDocument.activeElement, pick);
    one(m.root.querySelector(`[data-zone="${PC}"]`), /^Pilih$/).click();
    await m.drops[0](["/tmp/bukti.pdf"]);
    const go = fkEl(m, "send|confirm");
    go.focus();
    go.click();
    assert.equal(go.getAttribute("aria-disabled"), "true");
    assert.ok(!go.hasAttribute("disabled"));
    finish({}); await tick();
    assert.equal(m.root.ownerDocument.activeElement, pick);
    m.panel.unmount();
  });
});

// ---- audit UI/UX 2 ----
test("tawaran masuk menampilkan ukuran dan sisa waktu menurut jam monoton engine", async () => {
  let mono = 5_000;
  const offered = (ms, total = 157286400) => (s) => {
    s.transfers = [{ ...s.transfers[1], total, state: { type: "offered" }, ...(ms === undefined ? {} : { answer_in_ms: ms }) }];
  };
  const realNow = Date.now;
  Date.now = () => 1; // jam dinding mundur tidak boleh memengaruhi hitung mundur
  const mounted = [];
  try {
    const m = await open(offered(42_000), {}, { now: () => mono });
    mounted.push(m);
    const li = () => m.root.querySelector("li[data-awaiting]");
    assert.equal(txt(li().querySelector("[data-size]")), "Ukuran 150.0 MB");
    assert.match(txt(li().querySelector("[data-deadline]")), /sekitar 42 detik/);
    const offer = m.s.transfers[0].offer;
    const partial = () => m.ipc.emit("tetituts://transfer", { type: "transfer", offer, done: 0, total: m.s.transfers[0].total, state: { type: "offered" } });
    mono += 12_000; // tanpa snapshot baru (event parsial saja): dihitung turun dari jam monoton UI
    partial();
    assert.match(txt(li().querySelector("[data-deadline]")), /sekitar 30 detik/);
    // Snapshot baru dari engine menyetel ulang sisa waktu.
    const s2 = structuredClone(m.s);
    s2.transfers[0].answer_in_ms = 20_000;
    m.panel.update(s2);
    assert.match(txt(li().querySelector("[data-deadline]")), /sekitar 20 detik/);
    // Event transfer parsial membawa nilai lama: tidak menyetel ulang.
    mono += 5_000;
    partial();
    assert.match(txt(li().querySelector("[data-deadline]")), /sekitar 15 detik/);
    mono += 20_000;
    partial();
    assert.match(txt(li().querySelector("[data-deadline]")), /hampir habis/);
    // Snapshot penuh berikutnya tanpa answer_in_ms: angka lama tidak dibiarkan tampil.
    const s3 = structuredClone(m.s);
    delete s3.transfers[0].answer_in_ms;
    m.panel.update(s3);
    assert.ok(li().querySelector("[data-deadline]").hidden);
    m.panel.unmount();
    // Tanpa answer_in_ms (engine lama): tidak menebak sisa waktu.
    const old = await open(offered(undefined), {}, { now: () => mono });
    mounted.push(old);
    assert.ok(old.root.querySelector("[data-deadline]").hidden);
    old.panel.unmount();
    // Berkas kosong tetap menampilkan ukurannya.
    const empty = await open(offered(1000, 0), {}, { now: () => mono });
    mounted.push(empty);
    assert.equal(txt(empty.root.querySelector("[data-size]")), "Ukuran 0 B");
    empty.panel.unmount();
    // Tawaran keluar tidak diberi hitung mundur penerima.
    const out = await open(withTransfer({ type: "offered" }, { direction: "send", answer_in_ms: 1000 }));
    mounted.push(out);
    assert.ok(!out.root.querySelector("[data-deadline]"));
    out.panel.unmount();
  } finally {
    Date.now = realNow;
    for (const x of mounted) x.panel.unmount(); // timer hitung mundur tidak boleh tertinggal
  }
});

test("transfer masuk selesai menampilkan berkasnya di folder tempat ia disimpan", async () => {
  const done = { type: "done", entries: [{ entry: "a.txt", outcome: { type: "published", renamed: null } }] };
  const saved = { direction: "receive", can_reveal: true };
  const m = await open(withTransfer(done, saved));
  one(m.root, /^Tampilkan berkas$/).click();
  await tick();
  // Tawaran ini yang dikirim, bukan folder dari pengaturan saat ini.
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "transfer_reveal").map((c) => c.args), [{ offer: OFFER }]);
  const fail = await open(withTransfer(done, saved), { transfer_reveal: () => { throw { code: "buka_folder_gagal", message: "Folder berkas ini tidak ditemukan lagi." }; } });
  one(fail.root, /^Tampilkan berkas$/).click();
  await tick();
  assert.match(txt(fail.root.querySelector("[data-note]")), /tidak ditemukan lagi/);
  // Kiriman keluar, papan klip/relay tanpa can_reveal, dan tanpa entri tersimpan: tanpa tombol.
  for (const [st, extra] of [
    [done, { ...saved, direction: "send" }],
    [done, { direction: "receive" }],
    [{ type: "done", entries: [{ entry: "a", outcome: { type: "skipped" } }] }, saved],
  ]) {
    const o = await open(withTransfer(st, extra));
    assert.equal(buttons(o.root, /^Tampilkan berkas$/).length, 0, JSON.stringify(extra));
  }
});

test("pilihan konflik terkunci sampai engine mengubah konflik, bukan sampai balasan IPC", async () => {
  let release;
  let sent = 0;
  const conflict = withTransfer({ type: "conflict", entries: ["a.txt", "b.txt"] }, { direction: "receive" });
  const m = await open(conflict, { transfer_resolve: () => { sent++; return new Promise((r) => { release = r; }); } });
  const locked = () => one(m.root, /^Lewati semua$/).getAttribute("aria-disabled") === "true";
  one(m.root, /^Lewati semua$/).click();
  one(m.root, /^Terapkan pilihan$/).click();
  await tick();
  one(m.root, /^Simpan lagi semua$/).click();
  one(m.root.querySelector('li[data-entry="a.txt"]'), /^Simpan lagi$/).click();
  for (const e of ["a.txt", "b.txt"]) {
    assert.match(txt(m.root.querySelector(`li[data-entry="${e}"]`)), /Pilihan: lewati/, e);
  }
  assert.ok(locked());
  assert.ok(m.root.querySelector('li[data-entry="a.txt"]').querySelector("input").hasAttribute("readonly"));
  // Balasan IPC tiba lebih dulu: masih terkunci, karena hasil engine belum terlihat.
  release();
  await tick();
  assert.ok(locked(), "balasan IPC bukan hasil resolusi");
  one(m.root, /^Simpan lagi semua$/).click();
  one(m.root, /^Terapkan pilihan$/).click();
  await tick();
  assert.equal(sent, 1);
  assert.match(txt(m.root.querySelector('li[data-entry="a.txt"]')), /Pilihan: lewati/);
  // Snapshot berikutnya dengan konflik yang sama: tetap terkunci; konflik berubah: terbuka.
  m.panel.update(structuredClone(m.s));
  assert.ok(locked());
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = { type: "conflict", entries: ["b.txt"] };
  m.panel.update(s2);
  assert.equal(one(m.root.querySelector('li[data-entry="b.txt"]'), /^Lewati$/).getAttribute("aria-disabled"), null);
  m.panel.unmount();
  // Perintah ditolak: langsung terbuka lagi.
  const bad = await open(conflict, { transfer_resolve: () => { throw { code: "x", message: "ditolak" }; } });
  one(bad.root, /^Lewati semua$/).click();
  one(bad.root, /^Terapkan pilihan$/).click();
  await tick();
  assert.equal(one(bad.root, /^Lewati semua$/).getAttribute("aria-disabled"), null);
  bad.panel.unmount();
});

test("fokus pindah ke sisa daftar atau judulnya saat kartu disembunyikan", async () => {
  const focused = [];
  const proto = Element.prototype;
  proto.focus = function () { focused.push(this); this.ownerDocument.activeElement = this; };
  try {
    const m = await open((s) => { s.transfers = [{ ...s.transfers[0], state: { type: "cancelled" } }]; });
    const hide = one(m.root, /^Sembunyikan$/);
    m.root.ownerDocument.activeElement = hide;
    hide.click();
    const heading = m.root.querySelector('[id="tr-daftar-judul"]');
    assert.ok(focused.at(-1) === heading, "judul daftar menerima fokus");
    assert.equal(heading.getAttribute("tabindex"), "-1");
    const m2 = await open((s) => { s.transfers = [{ ...s.transfers[0], state: { type: "failed", why: "declined" } }]; });
    const clear = one(m2.root, /^Bersihkan riwayat$/);
    m2.root.ownerDocument.activeElement = clear;
    clear.click();
    assert.ok(focused.at(-1) === m2.root.querySelector('[id="tr-daftar-judul"]'), "Bersihkan riwayat yang hilang memindah fokus");
  } finally {
    delete proto.focus;
  }
});

test("transfer berakhir bisa disembunyikan satu per satu atau sekaligus", async () => {
  const m = await open((s) => {
    const a = s.transfers[0];
    s.transfers = [
      { ...a, offer: "c1".repeat(16), state: { type: "cancelled" } },
      { ...a, offer: "c2".repeat(16), state: { type: "failed", why: "declined" } },
      { ...a, offer: "c3".repeat(16), state: { type: "running" } },
    ];
  });
  const shown = () => m.root.querySelectorAll("li[data-transfer]").map((li) => li.getAttribute("data-transfer"));
  const clear = one(m.root, /^Bersihkan riwayat$/);
  assert.equal(clear.hidden, false);
  one(m.root.querySelector(`[data-transfer="${"c1".repeat(16)}"]`), /^Sembunyikan$/).click();
  assert.deepEqual(shown(), ["c2".repeat(16), "c3".repeat(16)]);
  assert.equal(buttons(m.root.querySelector(`[data-transfer="${"c3".repeat(16)}"]`), /^Sembunyikan$/).length, 0, "transfer berjalan tidak bisa disembunyikan");
  clear.click();
  assert.deepEqual(shown(), ["c3".repeat(16)]);
  assert.equal(clear.hidden, true);
  assert.match(m.root.querySelector("[data-announce]").textContent, /disembunyikan/);
  // Snapshot berikutnya tidak memunculkan kembali yang sudah disembunyikan.
  m.panel.update(structuredClone(m.s));
  assert.deepEqual(shown(), ["c3".repeat(16)]);
});

test("konflik banyak nama: pilihan untuk semua lalu Terapkan", async () => {
  const m = await open(withTransfer({ type: "conflict", entries: ["a.txt", "b.txt", "c.txt"] }, { direction: "receive" }));
  assert.match(txt(m.root), /Berkas yang sudah ada tidak ditimpa/);
  one(m.root, /^Lewati semua$/).click();
  one(m.root, /^Terapkan pilihan$/).click();
  await tick();
  const calls = m.ipc.calls().filter((c) => c.cmd === "transfer_resolve");
  assert.deepEqual(calls[0].args.actions, ["a.txt", "b.txt", "c.txt"].map((entry) => ({ entry, action: { type: "skip" } })));
  const single = await open(withTransfer({ type: "conflict", entries: ["a.txt"] }, { direction: "receive" }));
  assert.equal(buttons(single.root, /semua$/).length, 0, "satu nama tidak butuh pilihan massal");
});

test("tujuan tanpa izin kirim berkas menawarkan jalan ke Perangkat", async () => {
  const shown = [];
  const m = await open((s) => { s.peers[1].online = true; });
  m.ctx.show = (p) => shown.push(p);
  const zone = m.root.querySelector(`[data-zone="${MAC}"]`);
  one(zone, /^Atur izin$/).click();
  assert.deepEqual(shown, ["devices"]);
  assert.equal(buttons(m.root.querySelector(`[data-zone="${PC}"]`), /^Atur izin$/).length, 0);
});

test("kunci konflik dilepas setelah batas waktu bila engine tidak mengubah apa pun", async () => {
  const realST = globalThis.setTimeout;
  const pending = [];
  globalThis.setTimeout = (fn, ms, ...a) => { if (ms === 5000) { pending.push(fn); return { unref() {} }; } return realST(fn, ms, ...a); };
  try {
    const m = await open(withTransfer({ type: "conflict", entries: ["a.txt"] }, { direction: "receive" }), { transfer_resolve: () => undefined });
    one(m.root, /^Lewati$/).click();
    one(m.root, /^Terapkan pilihan$/).click();
    await tick();
    assert.equal(one(m.root, /^Lewati$/).getAttribute("aria-disabled"), "true");
    assert.equal(pending.length, 1);
    pending[0](); // mis. engine menolak semua nama lewat Notice: konflik tetap sama
    assert.equal(one(m.root, /^Lewati$/).getAttribute("aria-disabled"), null);
    m.panel.unmount();
  } finally {
    globalThis.setTimeout = realST;
  }
});

test("jawaban terlambat pengiriman lama tidak membuka kunci pengiriman baru", async () => {
  const realST = globalThis.setTimeout;
  const timers = [];
  globalThis.setTimeout = (fn, ms, ...a) => { if (ms === 5000) { timers.push(fn); return { unref() {} }; } return realST(fn, ms, ...a); };
  try {
    const pending = [];
    const m = await open(withTransfer({ type: "conflict", entries: ["a.txt"] }, { direction: "receive" }), {
      transfer_resolve: () => new Promise((res, rej) => pending.push({ res, rej })),
    });
    const busy = () => one(m.root, /^Terapkan pilihan$/).getAttribute("aria-busy") === "true";
    one(m.root, /^Lewati$/).click();
    one(m.root, /^Terapkan pilihan$/).click();
    await tick();
    assert.equal(timers.length, 0, "batas waktu baru dimulai setelah engine menerima perintah");
    pending[0].res();
    await tick();
    assert.equal(timers.length, 1);
    timers[0](); // engine tidak mengubah apa pun: kunci dilepas
    assert.ok(!busy());
    one(m.root, /^Simpan lagi$/).click();
    one(m.root, /^Terapkan pilihan$/).click();
    await tick();
    assert.equal(pending.length, 2);
    assert.ok(busy());
    timers[0](); // timer pengiriman lama terpanggil lagi: tidak berpengaruh
    assert.ok(busy(), "timer lama tidak melepas kunci baru");
    m.panel.unmount();
  } finally {
    globalThis.setTimeout = realST;
  }
});

test("ID tawaran yang disembunyikan lalu dipakai ulang untuk tawaran aktif tampil lagi", async () => {
  const m = await open((s) => { s.transfers = [{ ...s.transfers[1], state: { type: "cancelled" } }]; });
  one(m.root, /^Sembunyikan$/).click();
  assert.equal(m.root.querySelectorAll("li[data-transfer]").length, 0);
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = { type: "offered" };
  m.panel.update(s2);
  const li = m.root.querySelector("li[data-awaiting]");
  assert.ok(li, "tawaran aktif dengan ID lama tampil");
  one(li, /^Terima$/);
  m.panel.unmount();
});

test("snapshot yang tertunda tidak memperpanjang hitung mundur tawaran yang sama", async () => {
  let mono = 0;
  const m = await open((s) => { s.transfers = [{ ...s.transfers[1], state: { type: "offered" }, answer_in_ms: 20_000 }]; }, {}, { now: () => mono });
  const deadline = () => txt(m.root.querySelector("[data-deadline]"));
  assert.match(deadline(), /sekitar 20 detik/);
  mono += 5_000;
  const late = structuredClone(m.s);
  late.transfers[0].answer_in_ms = 24_000; // dibangun lebih awal, tiba terlambat
  m.panel.update(late);
  assert.match(deadline(), /sekitar 15 detik/);
  m.panel.unmount();
});

test("event parsial yang mengubah keadaan mencabut can_reveal sampai snapshot penuh", async () => {
  const done = (entry) => ({ type: "done", entries: [{ entry, outcome: { type: "published", renamed: null } }] });
  const m = await open(withTransfer(done("lama.txt"), { direction: "receive", can_reveal: true }));
  assert.equal(buttons(m.root, /^Tampilkan berkas$/).length, 1);
  const offer = m.s.transfers[0].offer;
  const total = m.s.transfers[0].total;
  // ID dipakai ulang: accepted lalu done untuk berkas baru, sebelum snapshot penuh tiba.
  m.ipc.emit("tetituts://transfer", { type: "transfer", offer, done: 0, total, state: { type: "accepted" } });
  m.ipc.emit("tetituts://transfer", { type: "transfer", offer, done: total, total, state: done("baru.txt") });
  assert.equal(buttons(m.root, /^Tampilkan berkas$/).length, 0, "belum dikonfirmasi snapshot penuh");
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = done("baru.txt");
  s2.transfers[0].can_reveal = true;
  m.panel.update(s2);
  assert.equal(buttons(m.root, /^Tampilkan berkas$/).length, 1);
  m.panel.unmount();
});

test("balasan sukses pengiriman lama tidak menimpa pesan gagal pengiriman baru", async () => {
  const realST = globalThis.setTimeout;
  const timers = [];
  globalThis.setTimeout = (fn, ms, ...a) => { if (ms === 5000) { timers.push(fn); return { unref() {} }; } return realST(fn, ms, ...a); };
  try {
    const pending = [];
    const m = await open(withTransfer({ type: "conflict", entries: ["a.txt"] }, { direction: "receive" }), {
      transfer_resolve: () => new Promise((res, rej) => pending.push({ res, rej })),
    });
    one(m.root, /^Lewati$/).click();
    one(m.root, /^Terapkan pilihan$/).click();
    // Konflik berubah (engine) sebelum balasan pertama: kunci lepas, kirim pilihan kedua.
    const s2 = structuredClone(m.s);
    s2.transfers[0].state = { type: "conflict", entries: ["b.txt"] };
    m.panel.update(s2);
    one(m.root, /^Lewati$/).click();
    one(m.root, /^Terapkan pilihan$/).click();
    pending[1].rej({ code: "x", message: "ditolak engine" });
    await tick();
    assert.match(txt(m.root.querySelector("[data-note]")), /Gagal: ditolak engine/);
    pending[0].res();
    await tick();
    assert.match(txt(m.root.querySelector("[data-note]")), /Gagal: ditolak engine/, "pesan terbaru dipertahankan");
    m.panel.unmount();
  } finally {
    globalThis.setTimeout = realST;
  }
});

test("event parsial berakhir -> aktif (ID dipakai ulang) menunggu snapshot penuh", async () => {
  const notes = [];
  const m = await open((s) => { s.transfers = [{ ...s.transfers[1], label: "catatan-lama.txt", state: { type: "cancelled" } }]; });
  m.ctx.notify = (t) => notes.push(t);
  m.root.hidden = true; // panel lain terbuka: tawaran baru biasanya memicu pemberitahuan
  const offer = m.s.transfers[0].offer;
  m.ipc.emit("tetituts://transfer", { type: "transfer", offer, done: 0, total: 1, state: { type: "offered" } });
  assert.equal(m.root.querySelector("li[data-awaiting]"), null, "belum ada Terima/Tolak untuk identitas lama");
  assert.ok(!notes.some((t) => /catatan-lama/.test(t)), "tidak ada pemberitahuan dengan nama lama");
  const s2 = structuredClone(m.s);
  s2.transfers[0] = { ...s2.transfers[0], label: "laporan-baru.txt", state: { type: "offered" } };
  m.panel.update(s2);
  assert.match(txt(m.root.querySelector("li[data-awaiting]")), /laporan-baru\.txt/);
  assert.ok(notes.some((t) => /laporan-baru/.test(t)));
  assert.ok(!notes.some((t) => /catatan-lama/.test(t)));
  m.panel.unmount();
});

test("ID tersembunyi dipakai transfer baru yang selesai sebelum snapshot: kartunya tampil", async () => {
  const done = (entry) => ({ type: "done", entries: [{ entry, outcome: { type: "published", renamed: null } }] });
  const m = await open((s) => { s.transfers = [{ ...s.transfers[1], label: "lama.txt", state: done("lama.txt"), can_reveal: true }]; });
  one(m.root, /^Sembunyikan$/).click();
  assert.equal(m.root.querySelectorAll("li[data-transfer]").length, 0);
  const offer = m.s.transfers[0].offer;
  m.ipc.emit("tetituts://transfer", { type: "transfer", offer, done: 0, total: 1, state: { type: "accepted" } });
  const s2 = structuredClone(m.s);
  s2.transfers[0] = { ...s2.transfers[0], label: "baru.txt", state: done("baru.txt"), can_reveal: true };
  m.panel.update(s2);
  assert.match(txt(m.root.querySelector("li[data-transfer]")), /baru\.txt/);
  // Snapshot berikutnya yang sama dengan saat disembunyikan tetap tersembunyi.
  one(m.root, /^Sembunyikan$/).click();
  m.panel.update(structuredClone(s2));
  assert.equal(m.root.querySelectorAll("li[data-transfer]").length, 0);
  m.panel.unmount();
});

test("event parsial pemakaian ulang mencabut Tampilkan berkas kartu lama yang masih terlihat", async () => {
  const done = { type: "done", entries: [{ entry: "lama.txt", outcome: { type: "published", renamed: null } }] };
  const m = await open(withTransfer(done, { direction: "receive", can_reveal: true }));
  assert.equal(buttons(m.root, /^Tampilkan berkas$/).length, 1);
  m.ipc.emit("tetituts://transfer", { type: "transfer", offer: m.s.transfers[0].offer, done: 0, total: 1, state: { type: "accepted" } });
  assert.equal(buttons(m.root, /^Tampilkan berkas$/).length, 0);
  m.panel.unmount();
});

test("transfer baru dengan ID, nama, dan hasil sama (ukuran beda) tidak tetap tersembunyi", async () => {
  const done = { type: "done", entries: [{ entry: "laporan.txt", outcome: { type: "published", renamed: null } }] };
  const m = await open((s) => { s.transfers = [{ ...s.transfers[1], label: "laporan.txt", total: 8, done: 8, state: done }]; });
  one(m.root, /^Sembunyikan$/).click();
  const offer = m.s.transfers[0].offer;
  m.ipc.emit("tetituts://transfer", { type: "transfer", offer, done: 0, total: 16, state: { type: "accepted" } });
  const s2 = structuredClone(m.s);
  s2.transfers[0] = { ...s2.transfers[0], total: 16, done: 16 };
  m.panel.update(s2);
  assert.equal(m.root.querySelectorAll("li[data-transfer]").length, 1);
  m.panel.unmount();
});

test("event parsial sesudah pemakaian ulang ditahan: hasil baru tidak tampil di bawah judul lama", async () => {
  const done = (entry) => ({ type: "done", entries: [{ entry, outcome: { type: "published", renamed: null } }] });
  const m = await open((s) => { s.transfers = [{ ...s.transfers[1], label: "lama.txt", state: done("lama.txt") }]; });
  const offer = m.s.transfers[0].offer;
  m.ipc.emit("tetituts://transfer", { type: "transfer", offer, done: 0, total: 1, state: { type: "accepted" } });
  m.ipc.emit("tetituts://transfer", { type: "transfer", offer, done: 1, total: 1, state: done("baru.txt") });
  const card = () => txt(m.root.querySelector("li[data-transfer]"));
  assert.doesNotMatch(card(), /baru\.txt/, "hasil baru menunggu identitas dari snapshot");
  const s2 = structuredClone(m.s);
  s2.transfers[0] = { ...s2.transfers[0], label: "baru.txt", state: done("baru.txt") };
  m.panel.update(s2);
  assert.match(card(), /baru\.txt/);
  assert.doesNotMatch(card(), /lama\.txt/);
  m.panel.unmount();
});

test("snapshot tersimpan yang dipancarkan ulang tidak mengembalikan identitas atau Tampilkan berkas transfer lama", async () => {
  const done = (entry) => ({ type: "done", entries: [{ entry, outcome: { type: "published", renamed: null } }] });
  const m = await open(withTransfer(done("lama.txt"), { direction: "receive", label: "lama.txt", can_reveal: true }));
  const offer = m.s.transfers[0].offer;
  const old = structuredClone(m.s);
  for (const st of ["accepted", "running", "verified"]) {
    m.ipc.emit("tetituts://transfer", { type: "transfer", offer, done: 0, total: 1, state: { type: st } });
  }
  // Izin OS berubah: desktop memancarkan ulang snapshot tersimpan yang masih memuat transfer lama.
  m.panel.update({ ...old, os_permissions: { ...old.os_permissions, accessibility: "granted" } });
  assert.equal(buttons(m.root, /^Tampilkan berkas$/).length, 0, "tombol lama tidak kembali");
  m.ipc.emit("tetituts://transfer", { type: "transfer", offer, done: 1, total: 1, state: done("baru.txt") });
  assert.doesNotMatch(txt(m.root.querySelector("li[data-transfer]")), /baru\.txt/, "hasil baru tidak di bawah judul lama");
  // Snapshot engine yang memuat transfer baru melepas penahanan.
  const s2 = structuredClone(old);
  s2.transfers[0] = { ...s2.transfers[0], label: "baru.txt", state: done("baru.txt"), can_reveal: true };
  m.panel.update(s2);
  assert.match(txt(m.root.querySelector("li[data-transfer]")), /baru\.txt/);
  assert.equal(buttons(m.root, /^Tampilkan berkas$/).length, 1);
  m.panel.unmount();
});
