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
  const dir = path.join(UI_DIR, "panels", "transfer");
  for (const file of [dir + ".js", ...fs.readdirSync(dir).filter(f => f.endsWith(".js")).map(f => path.join(dir, f))]) {
    const src = fs.readFileSync(file, "utf8");
    assert.doesNotMatch(src, /__TAURI__|innerHTML/, file);
  }
});

const variants = [
  [{ type: "queued" }, /Queued/],
  [{ type: "preparing" }, /Preparing files to send/],
  [{ type: "offered" }, /Waiting for the recipient/],
  [{ type: "accepted" }, /Offer accepted/],
  [{ type: "running" }, /In progress/],
  [{ type: "suspended" }, /Disconnected\. Keep both apps open to resume/],
  [{ type: "verified" }, /Verified/],
  [{ type: "conflict", entries: ["a.txt"] }, /Some names already exist in the destination folder/],
  [{ type: "failed", why: "disk penuh" }, /Failed: unknown reason/],
  [{ type: "cancelled" }, /Canceled/],
  [{ type: "done", entries: [{ entry: "x", outcome: { type: "skipped" } }] }, /Saved 0 of 1 item/],
];
for (const [st, re] of variants) {
  test(`render TransferState ${st.type}`, async () => {
    const m = await open(withTransfer(st));
    const li = m.root.querySelector(`[data-transfer="${OFFER}"]`);
    assert.match(txt(li), re);
    assert.equal(li.getAttribute("data-state"), st.type);
    if (["queued", "preparing"].includes(st.type)) {
      assert.doesNotMatch(txt(li), /Waiting for the recipient/);
      one(li, /^Cancel transfer$/);
    }
  });
}

test("Transfer failures identify a full destination, a changed source and older peers without details", async () => {
  for (const [why, expected] of [
    ["no_space", /insufficient disk space on the receiving computer.*[Ff]ree up space/],
    ["source_changed", /source files changed.*[Ss]end.*again/],
    ["peer_error", /[Cc]heck Sharing on the other computer/],
  ]) {
    const m = await open(withTransfer({ type: "failed", why }));
    const row = m.root.querySelector(`[data-transfer="${OFFER}"]`);
    assert.match(txt(row), expected);
    assert.doesNotMatch(txt(row), /will resume/);
    m.panel.unmount();
  }
});

test("arah, peer koneksi (lewat), nama, progres, laju, laju macet, tombol batal", async () => {
  let t = 1000;
  const m = await open(undefined, {}, { now: () => t });
  try {
    const li = m.root.querySelector(`[data-transfer="${OFFER}"]`);
    const body = txt(li);
    assert.match(body, /Sending via Office PC/);
    assert.match(body, /report\.pdf and 2 other files/);
    assert.match(body, /50\.0 MB of 150\.0 MB \(33%\)/);
    // laju dari dua snapshot berurutan
    t = 3000;
    const s2 = structuredClone(m.s);
    s2.transfers[0].done += 2 * 1024 * 1024;
    m.panel.update(s2);
    assert.match(txt(m.root.querySelector(`[data-transfer="${OFFER}"]`)), /1\.0 MB\/s · About 1m 38s left/);
    // macet > 3 dtk tanpa kemajuan: laju lama tidak ditampilkan lagi
    t = 7000;
    m.panel.update(structuredClone(s2));
    assert.ok(!/\/s/.test(txt(m.root.querySelector(`[data-transfer="${OFFER}"]`))));
    const recv = txt(m.root.querySelector(`[data-transfer="${RECV}"]`));
    assert.match(recv, /Receiving via Mac Mini/);
    assert.ok(!/from Mac Mini/.test(recv), recv);
    one(li, /^Cancel transfer$/).click();
    await tick();
    assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "transfer_cancel"), [{ cmd: "transfer_cancel", args: { offer: OFFER } }]);
  } finally { m.panel.unmount(); }
});

test("event tetituts://transfer memperbarui progres", async () => {
  const m = await open();
  m.ipc.emit("tetituts://transfer", { type: "transfer", offer: OFFER, done: 157286400, total: 157286400, state: { type: "verified" } });
  assert.match(txt(m.root.querySelector(`[data-transfer="${OFFER}"]`)), /Verified/);
});

test("destination setup counts items without moving Cancel or reporting a save", () => withFocus(async () => {
  for (const direction of ["send", "receive"]) {
    const m = await open(withTransfer({ type: "accepted" }, {
      direction, done: 0, total: 8192, destination_progress: { prepared: 0, total: 10000 },
    }));
    const card = () => m.root.querySelector("[data-transfer]");
    const meter = card().querySelector("progress");
    const cancel = one(card(), /^Cancel transfer$/);
    assert.match(txt(card()), /Preparing the destination folder/);
    assert.match(meter.getAttribute("aria-label"), /destination folder/);
    assert.equal(meter.getAttribute("max"), "10000");
    assert.equal(meter.getAttribute("value"), "0");
    cancel.focus();
    const next = structuredClone(m.s);
    next.transfers[0].destination_progress.prepared = 4269;
    m.panel.update(next);
    assert.ok(card().querySelector("progress") === meter);
    assert.ok(cancel.ownerDocument.activeElement === cancel);
    assert.equal(meter.getAttribute("value"), "4269");
    assert.equal(meter.getAttribute("aria-valuetext"), "Prepared 4269 of 10000 items");
    assert.equal(card().querySelector("[data-progress]").textContent, "Prepared 4269 of 10000 items");
    assert.equal(card().querySelector("[data-estimate]").textContent, "");
    assert.doesNotMatch(txt(card()), /Saved|KB|100%|verified/i);
    const ready = structuredClone(next);
    delete ready.transfers[0].destination_progress;
    m.panel.update(ready);
    assert.doesNotMatch(txt(card()), /destination folder|Prepared 4269/);
    assert.equal(card().querySelector("progress").getAttribute("max"), "8192");
    assert.equal(card().querySelector("progress").hasAttribute("aria-valuetext"), false);
    assert.ok(one(card(), /^Cancel transfer$/).ownerDocument.activeElement === one(card(), /^Cancel transfer$/));
    m.panel.unmount();
  }
}));

test("destination setup discards invalid counts and never leaks into data or retries", async () => {
  const m = await open(withTransfer({ type: "accepted" }, { direction: "send", total: 0, done: 0 }));
  const card = () => m.root.querySelector("[data-transfer]");
  for (const counter of [{ prepared: 0, total: 0 }, { prepared: 4, total: 3 },
    { prepared: -1, total: 2 }, { prepared: 0.5, total: 5 }, { prepared: 1, total: 1 }]) {
    const state = structuredClone(m.s);
    state.transfers[0].destination_progress = counter;
    m.panel.update(state);
    const meter = card().querySelector("progress");
    if (counter.total === 1) {
      assert.equal(meter.getAttribute("aria-valuetext"), "Prepared 1 of 1 item");
    } else {
      assert.equal(meter.hasAttribute("value"), false);
      assert.equal(meter.hasAttribute("aria-valuetext"), false);
    }
    assert.doesNotMatch(txt(card()), /NaN|Infinity|saved|100%/i);
  }
  for (const type of ["running", "suspended", "accepted"]) {
    m.ipc.emit("tetituts://transfer", { type: "transfer", offer: m.s.transfers[0].offer,
      state: { type }, done: 4, total: 16 });
    assert.doesNotMatch(txt(card()), /Prepared 1|destination folder/);
    assert.equal(card().querySelector("progress").getAttribute("max"), "16");
  }
  m.panel.unmount();
});

test("destination setup timeout explains what to check before retrying", async () => {
  const m = await open(withTransfer({ type: "failed", why: "setup_timeout" }, { direction: "send", relay: true }));
  const result = txt(m.root.querySelector("[data-transfer]"));
  assert.match(result, /destination folder/i);
  assert.match(result, /space/i);
  assert.doesNotMatch(result, /recipient did not respond|what was saved|setup_timeout/);
  m.panel.unmount();
});

test("receiver shows save progress by item without moving keyboard focus or claiming success", () => withFocus(async () => {
  const m = await open(withTransfer({ type: "verified" }, {
    direction: "receive", done: 8192, total: 8192, saving: { processed: 0, total: 30 },
  }));
  const card = m.root.querySelector("[data-transfer]");
  const meter = card.querySelector("progress");
  const cancel = one(card, /^Cancel transfer$/);
  assert.match(txt(card), /Verified\. Saving files/);
  assert.match(meter.getAttribute("aria-label"), /Saving/);
  assert.equal(meter.getAttribute("max"), "30");
  assert.equal(meter.getAttribute("value"), "0");
  cancel.focus();
  const next = structuredClone(m.s);
  next.transfers[0].saving.processed = 12;
  m.panel.update(next);
  assert.ok(m.root.querySelector("[data-transfer]") === card);
  assert.ok(card.querySelector("progress") === meter);
  assert.ok(cancel.ownerDocument.activeElement === cancel);
  assert.equal(meter.getAttribute("value"), "12");
  assert.equal(meter.getAttribute("aria-valuetext"), "Processed 12 of 30 items");
  assert.equal(card.querySelector("[data-progress]").textContent, "Processed 12 of 30 items");
  assert.equal(card.querySelector("[data-estimate]").textContent, "");
  assert.doesNotMatch(txt(card), /100%|Saved 12|KB\/s/);
  const conflict = structuredClone(next);
  delete conflict.transfers[0].saving;
  conflict.transfers[0].state = { type: "conflict", entries: ["taken.txt"] };
  m.panel.update(conflict);
  assert.ok(!m.root.querySelector("[data-transfer]").querySelector("progress"));
  assert.doesNotMatch(txt(m.root), /Processed 12/);
}));

test("verified bytes never impersonate a save receipt, including older or invalid counters", async () => {
  const m = await open(withTransfer({ type: "verified" }, { direction: "send", done: 3, total: 3 }));
  const card = () => m.root.querySelector("[data-transfer]");
  assert.match(txt(card()), /Waiting for the recipient to finish/);
  assert.equal(card().querySelector("progress").hasAttribute("value"), false);
  for (const saving of [{ processed: 1, total: 1 }, null, { processed: -1, total: 2 },
    { processed: 9, total: 2 }, { processed: 0.5, total: 3 }, { processed: 0, total: 0 }]) {
    const next = structuredClone(m.s);
    Object.assign(next.transfers[0], { direction: "receive", saving });
    m.panel.update(next);
    const meter = card().querySelector("progress");
    if (saving?.total === 1) {
      assert.equal(meter.getAttribute("aria-valuetext"), "Processed 1 of 1 item");
    } else {
      assert.equal(meter.hasAttribute("value"), false);
      assert.equal(meter.hasAttribute("aria-valuetext"), false);
      assert.doesNotMatch(txt(card()), /100%|Processed|NaN/);
    }
  }
});

test("speed and ETA ignore duplicate bursts, pauses, unknown totals and completed bytes", async () => {
  let now = 0;
  const m = await open(withTransfer({ type: "running" }, { done: 0, total: 2048 }), {}, { now: () => now });
  const estimate = () => m.root.querySelector("[data-estimate]").textContent;
  const event = (done, total = 2048, type = "running") =>
    m.ipc.emit("tetituts://transfer", { offer: OFFER, done, total, state: { type } });
  now = 10;
  event(64);
  assert.equal(estimate(), "");
  now = 1000;
  event(1024);
  assert.equal(estimate(), "1.0 KB/s · About 1s left");
  event(1024, 2048, "suspended");
  assert.equal(estimate(), "");
  now = 3000;
  event(1024);
  assert.equal(estimate(), "");
  now = 4000;
  event(1536, 0);
  assert.equal(estimate(), "512 B/s");
  assert.ok(!m.root.querySelector("progress").hasAttribute("value"));
  now = 5000;
  event(2048);
  assert.equal(estimate(), "");
  assert.match(txt(m.root), /100%/);
  assert.doesNotMatch(txt(m.root), /Saved/);
  m.panel.unmount();
});

test("pembatalan tanpa status palsu sampai backend berubah", async () => {
  const m = await open(withTransfer({ type: "running" }));
  one(m.root, /^Cancel transfer$/).click();
  await tick();
  let body = txt(m.root);
  assert.ok(!/canceled|saved/i.test(body), body);
  assert.match(body, /Waiting for cancellation confirmation/);
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = { type: "cancelled" };
  m.panel.update(s2);
  assert.match(txt(m.root), /Canceled/);
});

test("an answer belongs to the manifest currently in view", async () => {
  const review = { token: "921", drop_folder: "Review folder", entries: [["docs/<file>.txt", 318]] };
  const m = await open(s => {
    s.transfers = [{ ...s.transfers[1], state: { type: "offered" }, review }];
  });
  assert.match(txt(m.root), /docs\/<file>\.txt/);
  assert.match(txt(m.root), /Drop destination: Review folder/);
  one(m.root, /^Accept$/).click();
  await tick();
  assert.deepEqual(m.ipc.calls().find(c => c.cmd === "transfer_answer").args,
    { offer: RECV, accept: true, token: "921" });
  const next = structuredClone(m.s);
  next.transfers[0].review = { token: "922", entries: [["replacement.txt", 318]] };
  m.panel.update(next);
  assert.match(txt(m.root), /replacement\.txt/);
  assert.doesNotMatch(txt(m.root), /Drop destination/);
  one(m.root, /^Decline$/).click();
  await tick();
  assert.equal(m.ipc.calls().filter(c => c.cmd === "transfer_answer").at(-1).args.token, "922");
  m.panel.unmount();
});

test("an offer accepts only one answer until the engine confirms it, without guessing its origin", async () => {
  const m = await open((s) => { s.transfers = [{ ...s.transfers[1], state: { type: "offered" } }]; });
  assert.match(txt(m.root), /Receiving via Mac Mini.*Accept this transfer\?/);
  assert.ok(!/from Mac Mini|Mac Mini offered/.test(txt(m.root)), txt(m.root));
  assert.equal(buttons(m.root, /^Cancel transfer$/).length, 0);
  one(m.root, /^Accept$/).click();
  one(m.root, /^Decline$/).click();
  await tick();
  const accepting = one(m.root, /^Accepting…$/);
  assert.equal(accepting.getAttribute("aria-busy"), "true");
  assert.equal(accepting.getAttribute("aria-disabled"), "true");
  assert.equal(one(m.root, /^Decline$/).getAttribute("aria-disabled"), "true");
  m.panel.update(structuredClone(m.s));
  accepting.click();
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "transfer_answer").map((c) => c.args), [
    { offer: RECV, accept: true },
  ]);
  m.ipc.emit("tetituts://transfer", { offer: RECV, state: { type: "accepted" } });
  assert.doesNotMatch(txt(m.root), /Accepting…|Decline/);
  assert.ok(/^[0-9a-f]{32}$/.test(RECV));
  m.panel.unmount();
});

test("pending answers are independent, preserve focus, and ignore stale errors after a reply", async () => {
  await withFocus(async () => {
    const responses = [];
    const m = await open(s => {
      const item = { ...s.transfers[1], state: { type: "offered" } };
      s.transfers = [item, { ...item, offer: OFFER }];
    }, { transfer_answer: args => new Promise((resolve, reject) => responses.push({ args, reject })) });
    const decline = fkEl(m, `t:${RECV}|decline`);
    decline.focus();
    decline.click();
    decline.click();
    assert.equal(m.doc.activeElement, fkEl(m, `t:${RECV}|decline`));
    assert.equal(m.doc.activeElement.textContent, "Declining…");
    fkEl(m, `t:${OFFER}|accept`).click();
    assert.deepEqual(responses.map(x => x.args), [{ offer: RECV, accept: false }, { offer: OFFER, accept: true }]);
    m.ipc.emit("tetituts://transfer", { offer: RECV, state: { type: "cancelled" } });
    responses[0].reject(Error("old failure"));
    responses[1].reject(Error("try later"));
    await tick();
    assert.doesNotMatch(txt(m.root), /old failure/);
    assert.match(txt(m.root), /try later/);
    const retry = fkEl(m, `t:${OFFER}|accept`);
    assert.ok(!retry.hasAttribute("aria-disabled"));
    retry.click();
    assert.equal(responses.length, 3);
    m.panel.unmount();
    responses[2].reject(Error("late"));
    await tick();
    assert.equal(m.root.children.length, 0);
  });
});

test("an unanswered command times out without guessing the outcome or unlocking a retry", async () => {
  const m = await open(withTransfer({ type: "offered" }, { direction: "receive" }));
  const realST = globalThis.setTimeout;
  const timeouts = [];
  try {
    globalThis.setTimeout = (fn, ms, ...args) => {
      if (ms > 0) { timeouts.push(fn); return { unref() {} }; }
      return realST(fn, ms, ...args);
    };
    one(m.root, /^Decline$/).click();
    await tick();
    assert.equal(timeouts.length, 1);
    timeouts[0]();
    assert.match(txt(m.root), /No confirmation yet/);
    one(m.root, /^Accept$/).click();
    timeouts[0]();
    assert.equal(one(m.root, /^Accepting…$/).getAttribute("aria-busy"), "true");
    m.s.transfers[0].label = "new offer";
    m.panel.update(m.s);
    timeouts[1]();
    assert.doesNotMatch(txt(m.root), /No confirmation yet|Accepting/);
  } finally {
    globalThis.setTimeout = realST;
    m.panel.unmount();
  }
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
  assert.deepEqual(notices[0].opts, { panel: "transfer", label: "View transfer", offer: newOffer.offer });
  const grid = m.root.querySelector('[class="transfer-grid"]');
  const first = grid.children.find(node => !node.hidden && node.tagName === "SECTION");
  assert.equal(first.getAttribute("data-transfers"), "pending");
  assert.equal(first.querySelector('[id="tr-action-title"]').tagName, "H2");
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
  assert.match(txt(m.root), /Sent via Office PC/);
  assert.equal(rows.length, 3);
  const byEntry = Object.fromEntries(rows.map((r) => [r.getAttribute("data-entry"), r.textContent]));
  assert.match(byEntry["report.pdf"], /Saved as report \(2\)\.pdf/);
  assert.match(byEntry["notes.txt"], /Skipped/);
  assert.match(byEntry["large.iso"], /Failed/);
  assert.equal(all(m.root).filter((e) => /\bSaved(?: as .+)?$/i.test(e.textContent) && e.children.length === 0).length, 1);
  assert.match(txt(m.root), /Saved 1 of 3 items/);
});

test("Done tanpa entri published tidak menampilkan 'selesai' sama sekali", async () => {
  const m = await open(withTransfer({ type: "done", entries: [{ entry: "a", outcome: { type: "failed" } }, { entry: "b", outcome: { type: "skipped" } }] }));
  assert.ok(!/\bSaved(?: as .+)?$/i.test(txt(m.root)), txt(m.root));
});

test("status lain tidak pernah menampilkan 'selesai'", async () => {
  for (const [st] of variants.filter(([x]) => x.type !== "done")) {
    const m = await open(withTransfer(st, { done: 157286400 }));
    assert.ok(!/\bSaved(?: as .+)?$/i.test(txt(m.root.querySelector(`[data-transfer="${OFFER}"]`))), st.type);
  }
});

test("entri pertama terbit lalu konflik, lalu hasil akhir parsial", async () => {
  const m = await open(withTransfer({ type: "conflict", entries: ["docs/report.txt"] }, { direction: "receive" }));
  assert.match(txt(m.root), /docs\/report\.txt/);
  assert.ok(!/\bSaved(?: as .+)?$/i.test(txt(m.root)));
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = { type: "done", entries: [
    { entry: "ok.txt", outcome: { type: "published", renamed: null } },
    { entry: "docs/report.txt", outcome: { type: "skipped" } },
  ] };
  m.panel.update(s2);
  assert.match(txt(m.root), /Saved 1 of 2 items/);
  assert.match(txt(m.root.querySelector('li[data-entry="ok.txt"]')), /Saved/);
  assert.match(txt(m.root.querySelector('li[data-entry="docs/report.txt"]')), /Skipped/);
});

test("konflik: transfer_resolve berbentuk arg_resolve_action.json; tanpa tebakan nama", async () => {
  const ex = readRawFixtures().events.arg_resolve_action;
  const m = await open(withTransfer({ type: "conflict", entries: [ex.entry, "b.txt", "c.txt"] }, { direction: "receive" }));
  const row = (e) => m.root.querySelector(`li[data-entry="${e}"]`);
  // rename tanpa nama ditolak
  one(row(ex.entry), /^Rename$/).click();
  assert.match(txt(m.root), /Enter a valid new name/);
  // terapkan sebelum semua dipilih: tidak memanggil
  one(m.root, /^Apply choices$/).click();
  await tick();
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "transfer_resolve").length, 0);
  const input = row(ex.entry).querySelector("input");
  assert.equal(input.value, "");
  input.value = ex.action.name;
  input.dispatch("input");
  one(row(ex.entry), /^Rename$/).click();
  one(row("b.txt"), /^Skip$/).click();
  one(row("c.txt"), /^Try same name again$/).click();
  one(m.root, /^Apply choices$/).click();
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
  one(m.root, /^Rename$/).click();
  assert.match(txt(m.root), /valid new name/);
});

// Bentuk data nyata TransferMgr::views(): `peer` = peer koneksi (di C pada relay B -> C: hub),
// kaki yang tersisa menerima TransferCancel{PeerGone} -> Failed{why:"peer_gone"}; hub: "relay_broken".
test("relay putus di C (peer = hub, why peer_gone): teks netral, tanpa tebakan asal/relay", async () => {
  const m = await open((s) => {
    s.me.controller = false;
    s.transfers = [{ ...s.transfers[1], peer: PC, state: { type: "offered" } }];
  });
  let body = txt(m.root);
  assert.match(body, /Receiving via Office PC/);
  assert.match(body, /Accept this transfer\?/);
  assert.ok(!/from Office PC|Office PC is offering/.test(body), body);
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = { type: "failed", why: "peer_gone" };
  m.panel.update(s2);
  body = txt(m.root);
  assert.match(body, /Failed: lost the connection to the computer/);
  assert.ok(!/peer_gone|relay/.test(body), body);
  assert.equal(buttons(m.root, /Cancel transfer/).length, 0);
});

test("a relay interruption at the controller explains how to restart the transfer", async () => {
  const m = await open(withTransfer({ type: "failed", why: "relay_broken" }));
  const body = txt(m.root);
  assert.match(body, /Failed: lost the connection through the controller\. Send the files again to restart the transfer/);
  assert.ok(!/relay_broken/.test(body));
});

test("transfer failure codes use readable explanations and a generic fallback", async () => {
  for (const [why, re] of [["no_answer", /Offer expired before confirmation arrived/], ["verify_failed", /file verification failed/], ["declined", /The recipient declined the offer/],
    ["expired", /transfer timed out.*saved/],
    ["peer_timeout", /timed out on the other computer.*saved/],
    ["constructor", /Failed: unknown reason/], ["io error: Permission denied (os error 13)", /Failed: unknown reason/], [undefined, /Failed: unknown reason/]]) {
    const m = await open(withTransfer({ type: "failed", why }));
    const body = txt(m.root);
    assert.match(body, re, why);
    assert.ok(!/constructor|Permission denied|function/.test(body), body);
  }
});

test("a declined offer is a final decision, not a cancellation or a failed transfer", async () => {
  for (const extra of [
    { direction: "send", counterparty: PC, peer: PC },
    { direction: "send", counterparty: MAC, peer: PC, relay: true },
    { direction: "receive", counterparty: PC, peer: PC },
  ]) {
    const m = await open(withTransfer({ type: "declined" }, extra));
    try {
      const card = m.root.querySelector("li[data-transfer]");
      const expected = extra.direction === "receive" ? "You declined this offer." : "The recipient declined the offer.";
      assert.equal(card.querySelector("[data-status]").textContent, expected);
      assert.doesNotMatch(txt(card), /Failed|Canceled|Receiving |Sending |Forwarding |again to restart/);
      assert.equal(buttons(card, /^(Accept|Decline|Cancel transfer)$/).length, 0);
      assert.equal(one(m.root, /^Clear history$/).hidden, false);
      one(card, /^Hide$/).click();
      assert.equal(m.root.querySelector("li[data-transfer]"), null);
    } finally { m.panel.unmount(); }
  }
});

test("late confirmation does not blame the recipient or report a cancellation", async () => {
  for (const [direction, relay] of [["send", false], ["send", true], ["receive", false], ["receive", true]]) {
    const m = await open(withTransfer({ type: "failed", why: "no_answer" }, { direction, relay }));
    try {
      const card = m.root.querySelector("li[data-transfer]");
      const status = card.querySelector("[data-status]").textContent;
      assert.match(status, direction === "receive"
        ? /Offer expired.*Ask the sender.*again/
        : /Offer expired before confirmation arrived.*Check Sharing.*before sending again/);
      assert.doesNotMatch(status, /Canceled|declined|restart the transfer|did not respond|before you replied/i);
      assert.equal(buttons(card, /^(Accept|Decline|Cancel transfer)$/).length, 0);
    } finally { m.panel.unmount(); }
  }
});

test("transfer headings distinguish the sender, final destination and forwarding computer", async () => {
  const receive = { direction: "receive", peer: PC, counterparty: PC, label: "draft.txt" };
  const m = await open(withTransfer({ type: "offered" }, receive));
  const heading = () => m.root.querySelector(`[data-transfer="${OFFER}"]`).querySelector("strong").textContent;
  const update = (extra, type = "running") => {
    Object.assign(m.s.transfers[0], extra, { state: { type } });
    m.panel.update(structuredClone(m.s));
  };
  assert.equal(heading(), "Receiving from Office PC: draft.txt");
  assert.doesNotMatch(m.root.querySelector("[data-announce]").textContent, /\?\./);
  update({}, "done");
  assert.equal(heading(), "Received from Office PC: draft.txt");
  assert.doesNotMatch(m.root.querySelector("[data-announce]").textContent, /\.\./);
  update({ counterparty: X, origin: { device: X, name: "Laptop B" } });
  assert.equal(heading(), "Receiving from Laptop B via Office PC: draft.txt");
  update({ direction: "send", origin: null, counterparty: MAC });
  assert.equal(heading(), "Sending to Mac Mini via Office PC: draft.txt");
  update({ relay: true, origin: { device: PC, name: "Untrusted alias" } });
  assert.equal(heading(), "Forwarding from Office PC to Mac Mini: draft.txt");
  update({ relay: false, origin: null, counterparty: PC }, "done");
  assert.equal(heading(), "Sent to Office PC: draft.txt");
  update({ counterparty: X }, "failed");
  assert.equal(heading(), "Transfer to computer 44444444 via Office PC: draft.txt");
  m.panel.unmount();
});

test("origin/relay dari backend (kontrak aditif G3) dibaca bila ada", async () => {
  const m = await open((s) => {
    s.me.controller = false;
    s.transfers = [{ ...s.transfers[1], peer: PC, origin: { device: X, name: "Laptop B" }, relay: true, state: { type: "offered" } }];
  });
  assert.match(txt(m.root), /Receiving via Office PC, from Laptop B/);
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = { type: "failed", why: "peer_gone" };
  m.panel.update(s2);
  assert.match(txt(m.root), /Failed: lost the connection to the computer\. Send the files again to restart the transfer through the controller/);
  for (const why of ["expired", "peer_timeout"]) {
    m.panel.update({ ...s2, transfers: [{ ...s2.transfers[0], state: { type: "failed", why } }] });
    assert.match(txt(m.root), /timed out.*Check what was saved/);
    assert.doesNotMatch(txt(m.root), /Send the files again to restart/);
  }
  m.panel.unmount();
});

test("drop menampilkan nama berkas dan penerima, konfirmasi mengirim satu kali", async () => {
  const m = await open();
  assert.equal(m.drops.length, 1);
  assert.match(txt(m.root), /Office PC/);
  assert.match(txt(m.root), /Destination folder: Downloads/);
  one(m.root.querySelector(`[data-zone="${PC}"]`), /^Select$/).click();
  await m.drops[0](["/tmp/a.txt", "/tmp/b.txt"]);
  assert.match(txt(m.root.querySelector("[data-send-review]")), /a\.txt.*b\.txt.*Send files to Office PC/);
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "files_send").length, 0);
  const confirm = one(m.root, /^Send files to Office PC$/);
  confirm.click();
  confirm.click();
  await tick();
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "files_send"), [{ cmd: "files_send", args: { peer: PC, relayed: false, paths: ["/tmp/a.txt", "/tmp/b.txt"] } }]);
  assert.match(txt(m.root), /Requested transfer of 2 items to Office PC/);
  assert.doesNotMatch(txt(m.root), /Offered 2 items/);
});

test("native drops track WebKit zoom and the monitor scale independently, even after resizing", async () => {
  for (const session of ["x11", "wayland", "macos", "windows"]) {
    const ipc = await lib("ipc");
    const m = await open(s => {
      s.settings.experimental.drag_native = true;
      s.backends = { session };
    }, {}, { on_file_drop: ipc.onFileDrop });
    const zone = () => m.root.querySelector(`[data-zone="${PC}"]`);
    m.doc.elementFromPoint = (x, y) => Math.abs(x - 317) < .01 && Math.abs(y - 104) < .01 ? zone() : null;
    for (const [outerWidth, scale, dpr] of [[824, 1.2, 1.2], [1033, 1.4, 2.8], [660, .6, 1.2], [800, 1, 2]]) {
      // WebKit on macOS always reports an outer width of zero.
      m.doc.defaultView = {
        devicePixelRatio: dpr, outerWidth: session === "macos" ? 0 : outerWidth, innerWidth: Math.floor(outerWidth / scale),
        visualViewport: { width: outerWidth / scale },
      };
      const units = session === "windows" ? dpr : scale;
      const position = { x: 317 * units, y: 104 * units };
      ipc.emit("tauri://drag-enter", { position });
      ipc.emit(ipc.EVENTS.drag_window, { width: outerWidth });
      assert.ok(zone().hasAttribute("data-file-hover"), `${session} ${scale}x${dpr}, before the pointer moves`);
      ipc.emit("tauri://drag-over", { position });
      assert.ok(zone().hasAttribute("data-file-hover"), `${session} ${scale}x${dpr}`);
      ipc.emit("tauri://drag-drop", { paths: ["/tmp/test.txt"], position });
      assert.match(txt(m.root.querySelector("[data-send-review]")), /Office PC.*test.txt/);
      one(m.root, /^Clear selection$/).click();
    }
    m.panel.unmount();
  }
});

test("native file events target the device at release using each WebView's coordinate units", async () => {
  for (const session of ["windows", "macos", "x11", "wayland"]) {
    const ipc = await lib("ipc");
    const m = await open(s => {
      s.settings.experimental.drag_native = true;
      s.backends = { session };
    }, {}, { on_file_drop: ipc.onFileDrop });
    m.doc.defaultView = { devicePixelRatio: 2 };
    const zone = () => m.root.querySelector(`[data-zone="${PC}"]`);
    m.doc.elementFromPoint = (x, y) => x === 12 && y === 8 ? zone().children[0] : null;
    const position = session === "windows" ? { x: 24, y: 16 } : { x: 12, y: 8 };
    ipc.emit("tauri://drag-enter", { position });
    assert.ok(zone().hasAttribute("data-file-hover"), session);
    ipc.emit("tauri://drag-over", { position: { x: 200, y: 15 } });
    assert.ok(!zone().hasAttribute("data-file-hover"));
    ipc.emit("tauri://drag-drop", { paths: ["/tmp/é.txt"], position });
    assert.match(txt(m.root.querySelector("[data-send-review]")), /Office PC.*é.txt/);
    assert.equal(m.ipc.calls().filter(c => c.cmd === "files_send").length, 0);
    ipc.emit("tauri://drag-enter", { position });
    m.s.peers[0].my_perms.files_send = false;
    m.panel.update(m.s);
    assert.ok(!zone().hasAttribute("data-file-hover"));
    ipc.emit("tauri://drag-drop", { paths: ["/tmp/b"], position });
    assert.ok(one(m.root, /^Send files$/).hasAttribute("aria-disabled"));
    assert.equal(m.ipc.calls().filter(c => c.cmd === "files_send").length, 0);
    m.panel.unmount();
  }
});

test("dropping on a Sharing recipient always stages a review, while Home respects its setting", async t => {
  const ipc = await lib("ipc");
  const m = await open(s => { s.settings.experimental.drag_native = false; }, {}, { on_file_drop: ipc.onFileDrop });
  t.after(() => m.panel.unmount());
  const zone = () => m.root.querySelector(`[data-zone="${PC}"]`);
  const position = { x: 40, y: 82 };
  m.doc.elementFromPoint = () => zone().children[0];
  ipc.emit("tauri://drag-over", { position });
  assert.ok(zone().hasAttribute("data-file-hover"));
  ipc.emit("tauri://drag-drop", { paths: ["/tmp/source.txt"], position });
  assert.match(txt(m.root.querySelector("[data-send-review]")), /Review 1 item for Office PC.*source.txt/);
  assert.ok(!fkEl(m, "send|confirm").hasAttribute("aria-disabled"));

  const home = m.doc.createElement("button");
  home.setAttribute("data-file-recipient", PC);
  m.doc.elementFromPoint = () => home;
  ipc.emit("tauri://drag-drop", { paths: ["/tmp/other.txt"], position });
  assert.ok(fkEl(m, "send|confirm").hasAttribute("aria-disabled"));

  m.doc.elementFromPoint = () => zone();
  m.s.peers[0].my_perms.files_send = false;
  m.panel.update(m.s);
  ipc.emit("tauri://drag-drop", { paths: ["/tmp/revoked.txt"], position });
  fkEl(m, "send|confirm").click();
  assert.ok(fkEl(m, "send|confirm").hasAttribute("aria-disabled"));
  assert.equal(m.ipc.calls().filter(c => c.cmd === "files_send").length, 0);
});

test("a device drop never silently switches between direct and relayed delivery", async () => {
  const m = await open(s => {
    s.me.controller = false;
    s.settings.experimental.drag_native = true;
  });
  const home = m.doc.createElement("button");
  home.setAttribute("data-file-recipient", PC);
  m.doc.elementFromPoint = () => home;
  m.root.hidden = true;
  m.drops[0](["/tmp/a"], { x: 1, y: 1 });
  assert.match(txt(m.root.querySelector("[data-send-review]")), /Office PC/);
  m.s.peers[0].online = false;
  m.s.roster = [{ id: PC, name: "Office PC", files_receive: true }];
  m.panel.update(m.s);
  assert.match(txt(m.root.querySelector("[data-drop-msg]")), /no longer available/);
  assert.ok(one(m.root, /^Send files$/).hasAttribute("aria-disabled"));
  m.s.settings.experimental.drag_native = false;
  m.panel.update(m.s);
  m.drops[0](["/tmp/b"], { x: 1, y: 1 });
  assert.ok(one(m.root, /^Send files$/).hasAttribute("aria-disabled"));
  m.panel.unmount();
});

test("holding Enter cannot select a recipient and send the draft", async () => {
  await withDetachFocus(async () => {
    const m = await open();
    const enter = (repeat) => {
      const target = m.doc.activeElement;
      let prevented = false;
      target.dispatch("keydown", { key: "Enter", repeat, preventDefault: () => { prevented = true; } });
      if (!prevented && target.tagName === "BUTTON") target.click();
    };
    await m.drops[0](["/example/report.pdf"]);
    assert.equal(m.doc.activeElement, fkEl(m, `z:${PC}|pick`));
    enter(false);
    const review = fkEl(m, "send|review");
    assert.equal(m.doc.activeElement, review);
    assert.equal(review.getAttribute("tabindex"), "-1");
    assert.match(txt(review), /Review 1 item for Office PC.*report\.pdf/);
    enter(true);
    fkEl(m, "send|confirm").focus();
    enter(true);
    assert.equal(m.ipc.calls().filter(c => c.cmd === "files_send").length, 0);
    enter(false);
    await tick();
    assert.deepEqual(m.ipc.calls().filter(c => c.cmd === "files_send").map(c => c.args),
      [{ peer: PC, relayed: false, paths: ["/example/report.pdf"] }]);
    m.panel.unmount();
  });
});

test("native file drag highlights only until leave/drop, previews replacement, and unregisters", async () => {
  const ipc = await lib("ipc");
  const toggles = [];
  const m = await open(undefined, {}, {
    on_file_drop: (drop, drag) => ipc.onFileDrop(drop, active => { toggles.push(active); drag(active); }),
  });
  const payload = { paths: ["/tmp/test.txt"] };
  const review = m.root.querySelector("[data-send-review]");
  ipc.emit("tauri://drag-enter", payload);
  ipc.emit("tauri://drag-over", { position: { x: 12, y: 10 } });
  assert.match(txt(m.root.querySelector("[data-dragging]")), /Release to review/);
  assert.ok(review.hidden);
  ipc.emit("tauri://drag-leave");
  assert.equal(m.root.querySelector("[data-dragging]"), null);
  ipc.emit("tauri://drag-over", {});
  ipc.emit("tauri://drag-drop", payload);
  assert.equal(m.root.querySelector("[data-dragging]"), null);
  assert.match(txt(review), /test\.txt/);
  ipc.emit("tauri://drag-enter", payload);
  assert.match(txt(m.root.querySelector("[data-dragging]")), /Release to replace/);
  ipc.emit("tauri://drag-drop", { paths: [] });
  assert.equal(m.root.querySelector("[data-dragging]"), null);
  assert.match(txt(review), /test\.txt/);
  assert.equal(ipc.calls().filter(c => c.cmd === "files_send").length, 0);
  m.panel.unmount();
  ipc.emit("tauri://drag-enter", payload);
  assert.deepEqual(toggles, [true, false, true, false, true, false]);
});

test("remove a single matching name, keep the chosen peer and freeze the batch while sending", async () => {
  await withFocus(async () => {
    let sent, finish;
    const m = await open(undefined, {
      files_send: args => new Promise(resolve => { sent = args; finish = resolve; }),
    });
    const paths = ["/a/test.txt", "/b/test.txt", "C:\\test\\log.txt"];
    await m.drops[0](paths);
    fkEl(m, `z:${PC}|pick`).click();
    const remove = () => m.root.querySelectorAll('[data-action="remove-file"]');
    const first = remove()[0];
    assert.match(first.getAttribute("aria-label"), /Remove \/a\/test\.txt.*1 of 3/);
    assert.match(remove()[1].getAttribute("aria-label"), /Remove \/b\/test\.txt.*2 of 3/);
    first.focus();
    first.click();
    first.click();
    assert.equal(remove().length, 2);
    assert.equal(m.doc.activeElement, remove()[0]);
    assert.equal(m.root.querySelector("bdi").getAttribute("data-tooltip"), "/b/test.txt");
    assert.equal(remove()[1].getAttribute("aria-label"), "Remove log.txt from selection, item 2 of 2");
    fkEl(m, "send|confirm").click();
    assert.deepEqual(sent, { peer: PC, relayed: false, paths: paths.slice(1) });
    assert.equal(remove()[0].getAttribute("aria-disabled"), "true");
    remove()[0].click();
    assert.equal(remove().length, 2);
    finish();
    await tick();
    assert.equal(remove().length, 0);
    m.panel.unmount();
  });
});

test("removing the final file returns focus to the picker and clears the recipient", async () => {
  await withFocus(async () => {
    const m = await open();
    await m.drops[0](["/a/old"]);
    fkEl(m, `z:${PC}|pick`).click();
    fkEl(m, "send|remove|0").click();
    assert.equal(m.doc.activeElement, fkEl(m, "send|pick"));
    assert.ok(m.root.querySelector("[data-send-review]").hidden);
    await m.drops[0](["/new"]);
    fkEl(m, "send|confirm").click();
    assert.equal(m.ipc.calls().filter(c => c.cmd === "files_send").length, 0);
    m.panel.unmount();
  });
});

test("zona drop menolak bila izin file mati (pengendali)", async () => {
  const m = await open((s) => { s.peers[1].online = true; });
  one(m.root.querySelector(`[data-zone="${MAC}"]`), /^Select$/).click();
  await m.drops[0](["/tmp/a.txt"]);
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "files_send").length, 0);
  assert.match(txt(m.root.querySelector(`[data-zone="${MAC}"]`)), /Mac Mini.*allow this computer to send files to Mac Mini/);
  assert.ok(m.root.querySelector('[data-action="send-files"]').getAttribute("aria-disabled") === "true");
});

test("zona drop di tujuan memakai roster; ditolak bila files_receive mati", async () => {
  const m = await open((s) => { s.me.controller = false; s.roster[0].files_receive = false; });
  assert.match(txt(m.root.querySelector(`[data-zone="${MAC}"]`)), /Mac Mini.*Tetituts/);
  await m.drops[0](["/tmp/a"]);
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "files_send").length, 0);
  assert.match(txt(m.root.querySelector(`[data-zone="${MAC}"]`)), /not accepting files/);
  const s2 = structuredClone(m.s);
  s2.roster[0].files_receive = true;
  m.panel.update(s2);
  one(m.root.querySelector(`[data-zone="${MAC}"]`), /^Select$/).click();
  one(m.root, /^Send files to Mac Mini$/).click();
  await tick();
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "files_send").map((c) => c.args), [{ peer: MAC, relayed: true, paths: ["/tmp/a"] }]);
});

test("two file-only peers can send directly without a controller or roster", async () => {
  const m = await open((s) => {
    s.me.controller = false;
    s.roster = [];
    s.peers[0].my_perms.control = false;
    s.peers[0].their_perms.control = false;
  });
  const zone = () => m.root.querySelector(`[data-zone="${PC}"]`);
  one(zone(), /^Select$/).click();
  await m.drops[0](["/tmp/direct.txt"]);
  one(m.root, /^Send files to Office PC$/).click();
  await tick();
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "files_send").map((c) => c.args),
    [{ peer: PC, relayed: false, paths: ["/tmp/direct.txt"] }]);

  const next = structuredClone(m.s);
  next.peers[0].their_perms.files_receive = false;
  next.roster = [{ id: PC, name: "Office PC", files_receive: true, receive_label: "old" }];
  m.panel.update(next);
  assert.equal(m.root.querySelectorAll(`[data-zone="${PC}"]`).length, 1);
  assert.match(txt(zone()), /not accepting files/);
  assert.ok(one(zone(), /^(Select|Selected)$/).hasAttribute("disabled"));
  next.peers[0].their_perms.files_receive = true;
  next.peers[0].caps = [];
  m.panel.update(structuredClone(next));
  assert.ok(one(zone(), /^(Select|Selected)$/).hasAttribute("disabled"));
});

// tujuan terpilih hilang -> tidak pernah jatuh ke zona lain; minta pilih ulang.
test("tujuan terpilih hilang: drop tidak dikirim ke perangkat lain", async () => {
  const m = await open((s) => { const c = structuredClone(s.peers[0]); c.id = X; c.name = "Laptop X"; s.peers.push(c); });
  one(m.root.querySelector(`[data-zone="${X}"]`), /^Select$/).click();
  const s2 = structuredClone(m.s);
  s2.peers = s2.peers.filter((p) => p.id === PC); // tersisa satu zona
  m.panel.update(s2);
  assert.match(txt(m.root.querySelector("[data-drop-msg]")), /no longer available\. Choose another computer/);
  await m.drops[0](["/tmp/rahasia.pdf"]);
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "files_send").length, 0);
  assert.ok(m.root.querySelector('[data-action="send-files"]').getAttribute("aria-disabled") === "true");
  // Draf tetap ada, pengguna memilih ulang dan mengonfirmasi.
  one(m.root.querySelector(`[data-zone="${PC}"]`), /^Select$/).click();
  one(m.root, /^Send files to Office PC$/).click();
  await tick();
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "files_send").map((c) => c.args), [{ peer: PC, relayed: false, paths: ["/tmp/rahasia.pdf"] }]);
});

test("drop dari panel lain membuka tinjauan, satu tujuan pun tidak mengirim bila dibatalkan", async () => {
  const m = await open((s) => { s.peers = s.peers.filter((p) => p.id === PC); });
  m.root.hidden = true;
  m.ctx.show = (panel) => { assert.equal(panel, "transfer"); m.root.hidden = false; };
  await m.drops[0](["/tmp/a"]);
  assert.equal(m.root.hidden, false);
  const review = m.root.querySelector("[data-send-review]");
  assert.equal(review.hidden, false);
  one(m.root.querySelector(`[data-zone="${PC}"]`), /^Select$/).click();
  one(review, /^Clear selection$/).click();
  assert.equal(review.hidden, true);
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "files_send").length, 0);
});

test("a running transfer stays in view above decisions and leads to its row", () => withFocus(async () => {
  const offer = n => String(n).repeat(32);
  const running = { offer: offer(1), peer: PC, direction: "send", label: "video.mp4", done: 30, total: 120, state: { type: "running" } };
  const waiting = { offer: offer(2), peer: PC, direction: "receive", label: "Photos", done: 0, total: 50, state: { type: "offered" }, answer_in_ms: 60000 };
  const m = await open(s => { s.transfers = [waiting, running]; });
  const line = m.root.querySelector('[data-action="running-summary"]');
  assert.equal(line.hidden, false);
  assert.match(txt(line), /Office PC.*25%/);
  line.click();
  assert.equal(m.doc.activeElement.getAttribute("data-transfer"), running.offer);
  line.focus();
  m.panel.update({ ...m.s, transfers: [waiting, { ...running, done: 60 }] });
  assert.match(txt(line), /50%/);
  assert.ok(m.doc.activeElement === line, "progress does not take the focus");
  // Without a decision above it, the list itself is at the top.
  m.panel.update({ ...m.s, transfers: [running] });
  assert.equal(line.hidden, true);
  assert.ok(!line.contains(m.doc.activeElement) && m.root.contains(m.doc.activeElement));
}));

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
  one(m.root.querySelector(`[data-zone="${PC}"]`), /^Select$/).click();
  one(review, /^Send files to Office PC$/).click();
  await tick();
  assert.deepEqual(sent, { peer: PC, relayed: false, paths: ["C:\\Dokumen\\tugas.txt"] });
  assert.match(txt(m.root), /Could not send files to Office PC.*Koneksi terputus/);
  assert.equal(review.hidden, false);
  const help = m.root.querySelector('[data-get-help="transfers"]');
  assert.equal(help.hidden, false);
  one(review, /^Clear selection$/).click();
  assert.equal(help.hidden, true, "help belongs to the failure");
});

test("Choose folder reviews the contents before sending and keeps the exact selected path", async t => {
  const path = String.raw`C:\Reports\Quarter 1`;
  let finish;
  const requests = [];
  const m = await open(s => { s.settings.experimental.drag_native = false; }, {
    pick_send_files: args => new Promise(resolve => { requests.push(args); finish = resolve; }),
  });
  t.after(() => m.panel.unmount());
  const folder = one(m.root, /^Choose folder…$/);
  const files = fkEl(m, "send|pick");
  const send = fkEl(m, "send|confirm");
  const sent = () => m.ipc.calls().filter(c => c.cmd === "files_send").map(c => c.args);
  fkEl(m, `z:${PC}|pick`).click();
  folder.click();
  files.click();
  folder.click();
  assert.deepEqual(requests, [{ folder: true }]);
  assert.equal(folder.getAttribute("aria-busy"), "true");
  assert.equal(files.getAttribute("aria-disabled"), "true");
  finish([path]);
  await tick();
  assert.equal(folder.getAttribute("aria-busy"), null);
  assert.equal(files.getAttribute("aria-disabled"), null);
  const review = m.root.querySelector("[data-send-review]");
  assert.match(txt(review), /Review folder for Office PC.*Quarter 1/);
  assert.match(txt(review), /subfolders/);
  assert.equal(send.textContent, "Send folder to Office PC");
  assert.deepEqual(sent(), []);

  files.click();
  send.click();
  assert.deepEqual(sent(), [], "a replacement dialog must block sending the old draft");
  assert.deepEqual(requests, [{ folder: true }, undefined]);
  finish([]);
  await tick();
  assert.match(txt(review), /Review folder for Office PC.*Quarter 1/);
  send.click();
  send.click();
  await tick();
  assert.deepEqual(sent(), [{ peer: PC, relayed: false, paths: [path] }]);
  assert.ok(review.hidden);
});

test("folder replacement requires a new recipient and a late picker cannot replace a drop", async t => {
  let finish;
  const m = await open(undefined, { pick_send_files: () => new Promise(resolve => { finish = resolve; }) });
  t.after(() => m.panel.unmount());
  const folder = m.root.querySelector('[data-action="pick-folder"]');
  const review = m.root.querySelector("[data-send-review]");
  await m.drops[0](["/example/old.txt"]);
  fkEl(m, `z:${PC}|pick`).click();
  folder.click();
  finish(["/example/Research"]);
  await tick();
  assert.match(txt(review), /Review selected folder.*Research/);
  assert.equal(fkEl(m, "send|confirm").getAttribute("aria-disabled"), "true");
  folder.click();
  await m.drops[0](["/example/latest.pdf"]);
  finish(["/example/late"]);
  await tick();
  assert.match(txt(review), /Review 1 item selected.*latest\.pdf/);
  assert.doesNotMatch(txt(review), /Review folder|Research|late\b/);
  assert.equal(m.ipc.calls().filter(c => c.cmd === "files_send").length, 0);
});

test("the picker describes review and warns that new files replace the draft", async () => {
  const m = await open(s => { s.peers = []; s.roster = []; });
  const picker = fkEl(m, "send|pick");
  const hint = m.root.querySelector(`[id="${picker.getAttribute("aria-describedby")}"]`);
  assert.match(hint.textContent, /Review before sending/);
  assert.match(txt(m.root.querySelector("[data-zones]")), /Connect a computer/);
  const art = m.root.querySelector('[class="ui-empty-art"]');
  assert.equal(art.getAttribute("aria-hidden"), "true");
  await m.drops[0](["/example/notes.txt"]);
  assert.equal(picker.textContent, "Replace files…");
  assert.match(hint.textContent, /replace this selection/);
  assert.equal(fkEl(m, "send|confirm").getAttribute("aria-disabled"), "true");
  fkEl(m, "send|clear").click();
  assert.equal(picker.textContent, "Choose files…");
  assert.match(hint.textContent, /Review before sending/);
  m.panel.unmount();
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
  assert.deepEqual(notices, [{ panel: "transfer", label: "Review files", review: true }]);
  assert.match(txt(m.root.querySelector("[data-send-review]")), /tugas\.txt/);
});

// roster tujuan memuat pengendali -> pengendali tampil sebagai zona drop.
test("tujuan -> hub: entri pengendali di roster tampil dan menerima drop", async () => {
  const m = await open((s) => {
    s.me.controller = false;
    s.roster = [{ id: PC, name: "Office PC", files_receive: true, receive_label: "Downloads" }, ...s.roster];
  });
  one(m.root.querySelector(`[data-zone="${PC}"]`), /^Select$/).click();
  await m.drops[0](["/tmp/a"]);
  one(m.root, /^Send files to Office PC$/).click();
  await tick();
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "files_send").map((c) => c.args), [{ peer: PC, relayed: false, paths: ["/tmp/a"] }]);
});

// harness tidak punya fokus; tes ini memberi Element.focus + document.activeElement minimal.
test("fokus dan isi input konflik bertahan saat snapshot transfer lain; wilayah aria-live tetap", async () => {
  const had = Object.hasOwn(Element.prototype, "focus");
  Element.prototype.focus = function () { this.ownerDocument.activeElement = this; };
  try {
    const m = await open((s) => { s.transfers = [s.transfers[0], { ...s.transfers[1] }]; });
    const liveBefore = ["[data-drop-msg]", "[data-announce]", "[data-clip-status]", "[data-clip-msg]"].map((q) => m.root.querySelector(q));
    const input = m.root.querySelector('li[data-entry="photos/a.jpg"]').querySelector("input");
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
    assert.equal(now.getAttribute("aria-label"), "New name for photos/a.jpg");
    assert.equal(now.value, "ba");
    // fokus tombol: setelah klik "Skip" fokus tetap di tombol setara
    const skip = one(m.root.querySelector('li[data-entry="photos/a.jpg"]'), /^Skip$/);
    skip.focus();
    skip.click();
    assert.ok(all(m.root).includes(m.doc.activeElement));
    assert.equal(m.doc.activeElement.textContent, "Skip");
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
  assert.match(ann.textContent, /Failed: insufficient disk space/);
});

test("drop tanpa tujuan jelas diminta memilih; unmount melepas drop dan event", async () => {
  const m = await open();
  await m.drops[0](["/tmp/a"]);
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "files_send").length, 0);
  assert.match(m.root.querySelector("[data-drop-msg]").textContent, /Select a target computer/);
  m.panel.unmount();
  assert.equal(m.drops.length, 0);
});

test("clipboard pause, status, and labels", async () => {
  const m = await open((s) => { s.clipboard = { paused: false, status: "receiving" }; });
  assert.match(txt(m.root.querySelector("[data-clip-status]")), /Preparing clipboard contents\. You can still use your local clipboard/);
  one(m.root, /^Pause sharing$/).click();
  await tick();
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "clipboard_pause").map((c) => c.args), [{ on: true }]);
  const s2 = structuredClone(m.s);
  s2.clipboard = { paused: false, status: "timed_out" };
  m.panel.update(s2);
  const timeout = txt(m.root.querySelector("[data-clip-status]"));
  assert.match(timeout, /timed out.*connection.*copy again/i);
  assert.doesNotMatch(timeout, /access|permission/i);
  s2.clipboard = { paused: false, status: "applied" };
  m.panel.update(s2);
  assert.match(txt(m.root.querySelector("[data-clip-status]")), /Ready to paste/);
  s2.clipboard = { paused: true, status: "idle" };
  m.panel.update(s2);
  assert.match(txt(m.root.querySelector("[data-clip-status]")), /paused/);
  one(m.root, /^Resume sharing$/).click();
  await tick();
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "clipboard_pause").at(-1).args, { on: false });
});

test("clipboard: asal dan penerima ditampilkan bila backend menyertakan (alur B -> C)", async () => {
  const m = await open((s) => { s.clipboard = { paused: false, status: "applied", origin: { device: X, name: "Laptop B" }, recipient: { device: PC, name: "PC C" } }; });
  assert.match(txt(m.root.querySelector("[data-clip-route]")), /From: Laptop B\. Recipient: PC C/);
});

test("a failed clipboard request offers help until the next one", async () => {
  let fail = true;
  const m = await open(s => { s.clipboard = { paused: false, status: "idle" }; }, {
    clipboard_send: () => { if (fail) throw Error("Link closed"); },
  });
  const help = m.root.querySelector('[data-get-help="clipboard"]');
  const send = () => m.root.querySelector(`[data-clip-peer="${PC}"]`).querySelectorAll("button").find(b => /Send clipboard/.test(b.textContent));
  assert.equal(help.hidden, true);
  send().click();
  await tick();
  assert.match(txt(m.root), /Could not send the clipboard.*Link closed/);
  assert.equal(help.hidden, false);
  fail = false;
  send().click();
  await tick();
  assert.equal(help.hidden, true);
  for (const status of ["timed_out", "unconfirmed", "failed", "too_large"]) {
    m.panel.update({ ...m.s, clipboard: { paused: false, status } });
    assert.equal(help.hidden, false, status);
  }
  m.panel.update({ ...m.s, clipboard: { paused: false, status: "applied" } });
  assert.equal(help.hidden, true);
});

test("kirim clipboard saat Broadcast aktif: clipboard_send tanpa broadcast_stop", async () => {
  const m = await open();
  assert.equal(m.s.focus.mode, "broadcast");
  one(m.root, /^Send clipboard to Office PC$/).click();
  await tick();
  const cmds = m.ipc.calls().map((c) => c.cmd);
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "clipboard_send").map((c) => c.args), [{ peer: PC }]);
  assert.ok(!cmds.includes("broadcast_stop"));
  assert.doesNotMatch(txt(m.root.querySelector("[data-clip-msg]")), /dikirim/i);
  // perangkat dengan izin clipboard mati: tidak memanggil
  one(m.root, /^Send clipboard to Mac Mini$/).click();
  await tick();
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "clipboard_send").length, 1);
});

test("papan klip dijeda mengunci tombol kirim meski izin tujuan lengkap", async () => {
  const m = await open((s) => { s.clipboard.paused = true; });
  const b = one(m.root, /^Send clipboard to Office PC$/);
  assert.equal(b.getAttribute("aria-disabled"), "true");
  assert.ok(!b.hasAttribute("disabled"));
  assert.match(b.getAttribute("aria-label"), /paused/);
  b.click();
  await tick();
  assert.equal(m.ipc.calls().filter((c) => c.cmd === "clipboard_send").length, 0);
});

// gerbang = my_perms.clip_read && their_perms.clip_write (dest_leg_ok, src/clip_sync.rs).
test("clipboard: tombol kirim mengikuti izin backend (clip_read saya + clip_write lawan)", async () => {
  const m = await open((s) => { const p = s.peers[0]; p.my_perms.clip_write = false; p.my_perms.clip_read = true; p.their_perms.clip_write = true; });
  const b = one(m.root, /^Send clipboard to Office PC$/);
  assert.equal(b.getAttribute("aria-disabled"), null);
  b.click();
  await tick();
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "clipboard_send").map((c) => c.args), [{ peer: PC }]);
  for (const [read, write] of [[false, true], [true, false]]) {
    const m2 = await open((s) => { const p = s.peers[0]; p.my_perms.clip_write = true; p.their_perms.clip_read = true; p.my_perms.clip_read = read; p.their_perms.clip_write = write; });
    const b2 = one(m2.root, /^Send clipboard to Office PC$/);
    assert.equal(b2.getAttribute("aria-disabled"), "true", `read=${read} write=${write}`);
    b2.click();
    await tick();
    assert.equal(m2.ipc.calls().filter((c) => c.cmd === "clipboard_send").length, 0);
  }
});

test("bukan pengendali: tombol kirim clipboard eksplisit tetap ada", async () => {
  const m = await open((s) => { s.me.controller = false; });
  assert.ok(buttons(m.root, /^Send clipboard to /).length > 0);
  assert.equal(buttons(m.root, /Pause sharing/).length, 1);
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
  assert.match(line.textContent, /70\.0 MB of 150\.0 MB/);
  // perubahan status tetap membangun ulang kartu itu saja
  const s3 = structuredClone(m.s);
  s3.transfers[1].state = { type: "suspended" };
  m.panel.update(s3);
  assert.ok(fkEl(m, `t:${OFFER}|cancel`) === before[0], "kartu lain tetap");
  assert.match(txt(m.root.querySelector(`[data-transfer="${RECV}"]`)), /Disconnected/);
  m.panel.unmount();
});

test("N-4a/N-2: Terima -> accepted, fokus pindah ke kartu transfer; focus() memakai preventScroll", async () => {
  await withFocus(async (opts) => {
    const m = await open((s) => { s.transfers = [{ ...s.transfers[1], state: { type: "offered" } }]; });
    one(m.root, /^Accept$/).focus();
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

for (const [action, state] of [["accept", "running"], ["decline", "declined"], ["decline", "cancelled"]]) {
  test(`${action} keeps the focused offer visible as it moves to Transfers (${state})`, async () => {
    await withDetachFocus(async () => {
      const m = await open(withTransfer({ type: "offered" }, { direction: "receive" }));
      const scrolled = [];
      Element.prototype.scrollIntoView = function (opts) { scrolled.push([this, opts.block]); };
      try {
        const pending = m.root.querySelector("[data-awaiting]");
        assert.equal(pending.getAttribute("tabindex"), "-1");
        const button = fkEl(m, `t:${OFFER}|${action}`);
        button.focus();
        button.click();
        assert.equal(m.doc.activeElement.getAttribute("aria-busy"), "true");
        assert.equal(scrolled.length, 0);
        m.ipc.emit("tetituts://transfer", { offer: OFFER, state: { type: state } });
        const moved = fkEl(m, `t:${OFFER}`);
        assert.equal(m.doc.activeElement, moved);
        assert.equal(moved.hasAttribute("data-awaiting"), false);
        assert.equal(scrolled.length, 1);
        assert.equal(scrolled[0][0], moved);
        assert.equal(scrolled[0][1], "nearest");
        m.ipc.emit("tetituts://transfer", { offer: OFFER, done: 500 });
        assert.equal(scrolled.length, 1);
      } finally {
        delete Element.prototype.scrollIntoView;
        m.panel.unmount();
      }
    });
  });
}

test("a late WebKit scroll keeps the focused conflict input visible without chasing old focus", async () => {
  const m = await open(withTransfer({ type: "conflict", entries: ["a.jpg"] }, { direction: "receive" }));
  const main = new Element("main", m.doc);
  main.append(m.root);
  main.getBoundingClientRect = () => ({ top: 150, bottom: 280, left: 0, right: 260 });
  const row = m.root.querySelector("[data-awaiting]");
  const input = row.querySelector("input");
  const decisions = row.closest("ul");
  const scrolled = [];
  let top = 220;
  input.matches = selector => selector.split(",").includes("input");
  input.getBoundingClientRect = () => ({ top, bottom: top + 34, left: 32, right: 220 });
  input.scrollIntoView = opts => scrolled.push(opts);
  m.doc.activeElement = input;
  try {
    decisions.dispatch("focusin", { target: input });
    // The native focus scroll occurs after dispatch, before the next task.
    top = 400;
    await tick();
    assert.deepEqual(scrolled, [{ block: "nearest", inline: "nearest" }]);
    decisions.dispatch("focusin", { target: input });
    m.doc.activeElement = row;
    await tick();
    assert.equal(scrolled.length, 1);
    m.doc.activeElement = input;
    top = 220;
    decisions.dispatch("focusin", { target: input });
    await tick();
    assert.equal(scrolled.length, 1);
  } finally {
    m.panel.unmount();
  }
});

test("when a pending offer disappears, focus moves to a safe remaining target", async () => {
  await withDetachFocus(async () => {
    const m = await open(s => { s.transfers = [extra(OFFER, "receive"), extra(RECV, "receive")]; });
    fkEl(m, `t:${OFFER}|decline`).focus();
    m.panel.update({ ...m.s, transfers: [m.s.transfers[1]] });
    assert.equal(m.doc.activeElement, fkEl(m, `t:${RECV}`));
    m.panel.update({ ...m.s, transfers: [] });
    assert.equal(m.doc.activeElement, m.root.querySelector('[id="tr-zona-judul"]'));
    m.panel.unmount();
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
    assert.equal(a.getAttribute("aria-label"), "New name for a.txt");
    assert.equal(a.value, "namabaru");
    assert.equal(`${a.selectionStart},${a.selectionEnd}`, "3,5");
  });
});

for (const previous of ["Rename", "Skip", "Skip all", "Try same names again"]) {
  test(`editing a name after ${previous} requires reconfirmation and keeps focus during progress`, async () => {
    await withFocus(async () => {
      const m = await open(withTransfer({ type: "conflict", entries: ["a.txt", "b.txt"] }, { direction: "receive" }));
      const row = () => m.root.querySelector('li[data-entry="a.txt"]');
      const input = () => row().querySelector("input");
      const apply = () => one(m.root, /^Apply choices$/);
      const calls = () => m.ipc.calls().filter((call) => call.cmd === "transfer_resolve");
      one(m.root, /^Skip all$/).click();
      if (previous === "Rename") {
        input().value = "first.pdf";
        input().dispatch("input");
        one(row(), /^Rename$/).click();
      } else if (previous === "Skip") one(row(), /^Skip$/).click();
      else if (previous === "Try same names again") one(m.root, /^Try same names again$/).click();
      assert.equal(apply().getAttribute("aria-disabled"), null);
      const live = input();
      live.focus();
      live.value = "final.pdf";
      live.setSelectionRange(2, 4);
      live.dispatch("input");
      assert.equal(apply().getAttribute("aria-disabled"), "true");
      assert.ok(row().querySelectorAll("button").every(b => b.getAttribute("aria-pressed") === "false"));
      assert.doesNotMatch(txt(row()), /Choice:|first.pdf/);
      const updated = structuredClone(m.s);
      updated.transfers[0].done++;
      m.panel.update(updated);
      assert.equal(input(), live);
      assert.equal(m.doc.activeElement, live);
      assert.deepEqual([live.selectionStart, live.selectionEnd], [2, 4]);
      apply().click();
      assert.equal(calls().length, 0);
      input().dispatch("keydown", { key: "Enter", isComposing: true });
      assert.equal(apply().getAttribute("aria-disabled"), "true");
      if (previous === "Rename" || previous === "Skip all") input().dispatch("keydown", { key: "Enter" });
      else one(row(), /^Rename$/).click();
      assert.match(txt(row()), /Choice: rename to final.pdf/);
      apply().click();
      await tick();
      assert.equal(calls().length, 1);
      assert.deepEqual(calls()[0].args.actions, [
        { entry: "a.txt", action: { type: "rename", name: "final.pdf" } },
        { entry: "b.txt", action: { type: previous === "Try same names again" ? "retry" : "skip" } },
      ]);
      m.panel.unmount();
    });
  });
}

for (const [mode, event] of [
  ["IME confirmation", { isComposing: true }],
  ["IME commit with key code 229", { keyCode: 229, isComposing: false }],
  ["held Enter", { repeat: true }],
  ["an already handled Enter", { defaultPrevented: true }],
]) {
  test(`a file name stays editable after ${mode} until a separate Enter`, async () => {
    await withFocus(async () => {
      const m = await open(withTransfer({ type: "conflict", entries: ["a.txt"] }, { direction: "receive" }));
      try {
        const field = () => m.root.querySelector('li[data-entry="a.txt"]').querySelector("input");
        const apply = () => one(m.root, /^Apply choices$/);
        const sent = () => m.ipc.calls().filter(c => c.cmd === "transfer_resolve");
        const draft = field();
        draft.focus();
        draft.value = "しごと.txt";
        draft.setSelectionRange(0, 3);
        draft.dispatch("input");
        let prevented = false;
        draft.dispatch("keydown", { key: "Enter", ...event, preventDefault() { prevented = true; } });
        assert.equal(prevented, false);
        assert.equal(apply().getAttribute("aria-disabled"), "true");
        assert.equal(one(m.root, /^Rename$/).getAttribute("aria-pressed"), "false");
        assert.ok(field() === draft, "keep the original input during composition");
        assert.ok(m.doc.activeElement === draft, "keep the caret in the name field");
        assert.deepEqual([draft.selectionStart, draft.selectionEnd], [0, 3]);
        draft.value = "仕事.txt";
        draft.dispatch("input");
        draft.dispatch("keydown", { key: "Enter", preventDefault() { prevented = true; } });
        assert.equal(prevented, true);
        assert.equal(apply().getAttribute("aria-disabled"), null);
        assert.equal(sent().length, 0);
        apply().click();
        await tick();
        assert.deepEqual(sent().map(c => c.args.actions), [[{ entry: "a.txt", action: { type: "rename", name: "仕事.txt" } }]]);
      } finally {
        m.panel.unmount();
      }
    });
  });
}

test("a late Enter from the input method cannot confirm a file name", async t => {
  const m = await open(withTransfer({ type: "conflict", entries: ["a.txt"] }, { direction: "receive" }));
  t.after(() => m.panel.unmount());
  const field = m.root.querySelector('li[data-entry="a.txt"]').querySelector("input");
  const apply = () => one(m.root, /^Apply choices$/);
  field.dispatch("compositionstart", { timeStamp: 100 });
  field.value = "한글";
  field.dispatch("input");
  // WebKitGTK with IBus delivers the physical Return after the commit,
  // but its timestamp still precedes both compositionend events.
  field.dispatch("compositionend", { timeStamp: 206, data: "" });
  field.dispatch("keydown", { key: "Process", keyCode: 229, timeStamp: 201 });
  field.dispatch("compositionend", { timeStamp: 253, data: "글" });
  field.dispatch("keydown", { key: "Enter", keyCode: 13, timeStamp: 200 });
  assert.equal(apply().getAttribute("aria-disabled"), "true");
  assert.ok(field === m.root.querySelector('li[data-entry="a.txt"]').querySelector("input"));
  field.dispatch("keyup", { key: "Enter", timeStamp: 240 });
  field.dispatch("keydown", { key: "Enter", keyCode: 13, timeStamp: 246 });
  assert.equal(apply().getAttribute("aria-disabled"), null);
  assert.equal(m.ipc.calls().filter(c => c.cmd === "transfer_resolve").length, 0);
  apply().click();
  await tick();
  assert.deepEqual(m.ipc.calls().find(c => c.cmd === "transfer_resolve").args.actions,
    [{ entry: "a.txt", action: { type: "rename", name: "한글" } }]);
});

test("Apply validates the visible name even when the WebView missed an input event", async () => {
  const m = await open(withTransfer({ type: "conflict", entries: ["a.txt"] }, { direction: "receive" }));
  const input = () => m.root.querySelector('li[data-entry="a.txt"]').querySelector("input");
  const apply = () => one(m.root, /^Apply choices$/);
  input().value = "first.pdf";
  one(m.root, /^Rename$/).click();
  input().value = "final.pdf";
  apply().click();
  assert.equal(m.ipc.calls().filter(c => c.cmd === "transfer_resolve").length, 0);
  assert.equal(input().value, "final.pdf");
  for (const name of [".TETITUTS-temp", "NUL.txt", "Lpt²", "x.", "x ", "x:y", "é".repeat(128)]) {
    input().value = name;
    one(m.root, /^Rename$/).click();
    assert.match(txt(m.root), /Enter a valid new name for a.txt/);
    const reason = name.length > 100 ? /shorter name/ : /[. ]$/.test(name) ? /at the end/
      : name.includes(":") ? /Remove “:” from the name/ : /name is reserved/;
    assert.match(txt(m.root.querySelector("[data-choice]")), reason);
    assert.equal(apply().getAttribute("aria-disabled"), "true");
  }
  m.panel.unmount();
});

test("N-4c: transfer_cancel gagal -> bendera batal dibersihkan, tombol muncul lagi, galat tampil", async () => {
  let n = 0;
  const m = await open(withTransfer({ type: "running" }), { transfer_cancel: () => { n++; throw new Error("koneksi putus"); } });
  one(m.root, /^Cancel transfer$/).click();
  await tick();
  const card = m.root.querySelector(`[data-transfer="${OFFER}"]`);
  assert.equal(n, 1);
  assert.ok(!/Waiting for cancellation confirmation/.test(txt(m.root)), txt(m.root));
  assert.match(txt(card), /Failed: koneksi putus/);
  one(card, /^Cancel transfer$/).click();
  await tick();
  assert.equal(n, 2);
});

test("N-4c: klik batal ganda sebelum backend menjawab hanya mengirim satu transfer_cancel", async () => {
  let n = 0;
  const m = await open(withTransfer({ type: "running" }), { transfer_cancel: () => { n++; } });
  const b = one(m.root, /^Cancel transfer$/);
  b.click();
  b.click();
  assert.match(txt(m.root), /Waiting for cancellation confirmation/);
  await tick();
  assert.equal(n, 1);
});

test("canceling freezes conflict actions even if an earlier resolution fails", async t => {
  let failResolve, failCancel;
  let attempts = 0;
  const m = await open(withTransfer({ type: "conflict", entries: ["a.txt", "b.txt"] }, { direction: "receive" }), {
    transfer_resolve: () => new Promise((_, reject) => { attempts++; failResolve = reject; }),
    transfer_cancel: () => new Promise((_, reject) => { failCancel = reject; }),
  });
  t.after(() => m.panel.unmount());
  one(m.root, /^Skip all$/).click();
  one(m.root, /^Apply choices$/).click();
  one(m.root, /^Cancel transfer$/).click();
  failResolve(Error("obsolete resolution"));
  await tick();
  assert.match(txt(m.root), /Waiting for cancellation/);
  assert.doesNotMatch(txt(m.root), /obsolete resolution/);
  assert.ok(m.root.querySelector("input").hasAttribute("readonly"));
  assert.equal(one(m.root, /^Apply choices$/).getAttribute("aria-disabled"), "true");
  one(m.root, /^Try same names again$/).click();
  one(m.root, /^Apply choices$/).click();
  assert.equal(attempts, 1);
  failCancel(Error("cannot cancel"));
  await tick();
  assert.match(txt(m.root), /cannot cancel/);
  assert.match(txt(m.root), /Choice: skip/);
  assert.equal(one(m.root, /^Apply choices$/).getAttribute("aria-disabled"), null);
});

test("cancellation timeout permits a manual retry and ignores the old request and stale controls", async t => {
  const pending = [];
  const m = await open(withTransfer({ type: "running" }), {
    transfer_cancel: () => new Promise((_, reject) => pending.push(reject)),
  });
  t.after(() => m.panel.unmount());
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const old = one(m.root, /^Cancel transfer$/);
  old.click();
  t.mock.timers.tick(8000);
  assert.match(txt(m.root), /Cancellation not confirmed/);
  assert.equal(pending.length, 1);
  old.click();
  assert.equal(pending.length, 1);
  one(m.root, /^Cancel transfer$/).click();
  assert.equal(pending.length, 2);
  pending[0](Error("old failure"));
  await new Promise(resolve => setImmediate(resolve));
  assert.match(txt(m.root), /Waiting for cancellation/);
  assert.doesNotMatch(txt(m.root), /old failure/);
  m.ipc.emit("tetituts://transfer", { offer: OFFER, state: { type: "cancelled" } });
  pending[1](Error("late failure"));
  await new Promise(resolve => setImmediate(resolve));
  t.mock.timers.tick(8000);
  assert.match(txt(m.root), /Canceled/);
  assert.doesNotMatch(txt(m.root), /late failure|Cancellation not confirmed/);
});

test("N-5: laju macet hilang lewat timer tanpa snapshot kedua", async () => {
  const realST = globalThis.setTimeout, realCT = globalThis.clearTimeout;
  let t = 1000;
  const timers = new Map();
  let id = 0;
  try {
    const m = await open(withTransfer({ type: "running" }), {}, { now: () => t });
    globalThis.setTimeout = (fn, ms) => { timers.set(++id, { fn, ms }); return id; };
    globalThis.clearTimeout = (i) => { timers.delete(i); };
    t = 2000;
    const s2 = structuredClone(m.s);
    s2.transfers[0].done += 1024 * 1024;
    m.panel.update(s2);
    const card = () => txt(m.root.querySelector(`[data-transfer="${OFFER}"]`));
    assert.match(card(), /1\.0 MB\/s/);
    assert.equal(timers.size, 1);
    const [{ fn, ms }] = timers.values();
    assert.ok(ms > 3000 && ms <= 3001, String(ms));
    t += ms;
    timers.clear();
    fn(); // hanya timer; tidak ada update
    assert.doesNotMatch(card(), /\/s|About .* left/);
    assert.equal(timers.size, 0, "tanpa laju tampil tidak ada timer lagi");
    m.panel.unmount();
  } finally { globalThis.setTimeout = realST; globalThis.clearTimeout = realCT; }
});

test("N-6: asal dibandingkan lewat device, bukan nama", async () => {
  const mk = (origin) => (s) => { s.me.controller = false; s.transfers = [{ ...s.transfers[1], peer: PC, origin, state: { type: "running" } }]; };
  let m = await open(mk({ device: PC, name: "Office PC" }));
  assert.match(txt(m.root), /Receiving from Office PC: photos/);
  // perangkat lain bernama sama: tetap "lewat ... dari ..."
  m = await open(mk({ device: X, name: "Office PC" }));
  assert.match(txt(m.root), /Receiving via Office PC · ID 33333333, from Office PC · ID 44444444: photos/);
});

test("N-6: pengumuman yang sama berturut-turut tetap diumumkan ulang", async () => {
  const m = await open(withTransfer({ type: "conflict", entries: ["a.txt"] }, { direction: "receive" }));
  const ann = m.root.querySelector("[data-announce]");
  one(m.root, /^Apply choices$/).click();
  const t1 = ann.textContent;
  one(m.root, /^Apply choices$/).click();
  const t2 = ann.textContent;
  assert.match(t1, /Choose an action for each conflicting name/);
  assert.notEqual(t1, t2);
  assert.equal(t1.trim(), t2.trim());
  const drop = m.root.querySelector("[data-drop-msg]");
  await m.drops[0](["/tmp/a"]);
  const d1 = drop.textContent;
  await m.drops[0](["/tmp/a"]);
  assert.match(d1, /Select a target computer/);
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
    const input = fkEl(m, `t:${RECV}|name|photos/a.jpg`);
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
  assert.equal(b.textContent, "Selected");
  // Nama aksesibel memuat teks yang terlihat (WCAG 2.5.3).
  assert.equal(b.getAttribute("aria-label"), "Selected: Office PC");
  assert.equal(fkEl(m, `z:${MAC}|pick`).getAttribute("aria-label"), "Select: Mac Mini");
  assert.equal(fkEl(m, `z:${MAC}|pick`).getAttribute("aria-pressed"), "false");
});

test("R2-2b: transfer_answer gagal -> galat tampil di kartu ([data-note])", async () => {
  const m = await open((s) => { s.transfers = [{ ...s.transfers[1], state: { type: "offered" } }]; }, { transfer_answer: () => { throw new Error("ditolak backend"); } });
  one(m.root, /^Accept$/).click();
  await tick();
  const note = m.root.querySelector(`[data-transfer="${RECV}"]`).querySelector("[data-note]");
  assert.ok(note, "data-note tidak ada di kartu");
  assert.match(note.textContent, /Failed: ditolak backend/);
});

test("R2-2c: nama peer berubah -> teks kartu, zona, dan tombol clipboard ikut berubah", async () => {
  const m = await open();
  const s2 = structuredClone(m.s);
  s2.peers.find((p) => p.id === PC).name = "PC Rumah";
  m.panel.update(s2);
  assert.match(txt(m.root.querySelector(`[data-transfer="${OFFER}"]`)), /Sending via PC Rumah/);
  assert.match(txt(m.root.querySelector(`[data-zone="${PC}"]`)), /PC Rumah/);
  assert.equal(fkEl(m, `c|send|${PC}`).textContent, "Send clipboard to PC Rumah");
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
  const realST = globalThis.setTimeout, realCT = globalThis.clearTimeout;
  let t = 1000;
  const timers = new Map();
  let id = 0;
  try {
    const m = await open(withTransfer({ type: "running" }), {}, { now: () => t });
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
  } finally { globalThis.setTimeout = realST; globalThis.clearTimeout = realCT; }
});

test("R2-3: klik ganda 'Apply choices' sebelum backend menjawab hanya mengirim satu transfer_resolve", async () => {
  let n = 0;
  const m = await open(withTransfer({ type: "conflict", entries: ["a.txt"] }, { direction: "receive" }), { transfer_resolve: () => { n++; } });
  one(m.root, /^Skip$/).click();
  const b = one(m.root, /^Apply choices$/);
  b.click();
  b.click();
  await tick();
  assert.equal(n, 1);
  // Balasan IPC saja tidak melepas kunci (hasil datang lewat snapshot): klik ulang tidak terkirim.
  one(m.root, /^Apply choices$/).click();
  await tick();
  assert.equal(n, 1);
  // Konflik berubah menurut engine: kunci dilepas, kirim ulang diizinkan.
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = { type: "conflict", entries: ["a.txt", "b.txt"] };
  m.panel.update(s2);
  one(m.root, /^Skip all$/).click();
  one(m.root, /^Apply choices$/).click();
  await tick();
  assert.equal(n, 2);
  m.panel.unmount();
});

// ---------------------------------------------------------------- WS-40/S3 (tiket K-19, review-WS-52-ulang-3 N3-1..N3-3)

test("N3-1: transfer_resolve yang selesai setelah unmount tidak memasang panel atau timer lagi", async () => {
  let release;
  const m = await open(withTransfer({ type: "conflict", entries: ["a.txt"] }, { direction: "receive" }), { transfer_resolve: () => new Promise((r) => { release = r; }) });
  one(m.root, /^Skip$/).click();
  one(m.root, /^Apply choices$/).click();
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

test("N3-3: 'Apply choices' ber-aria-busy dan aria-disabled selama menunggu backend, lalu normal", async () => {
  let release;
  const m = await open(withTransfer({ type: "conflict", entries: ["a.txt"] }, { direction: "receive" }), { transfer_resolve: () => new Promise((r) => { release = r; }) });
  one(m.root, /^Skip$/).click();
  const idle = one(m.root, /^Apply choices$/);
  assert.ok(idle.getAttribute("aria-busy") === null && idle.getAttribute("aria-disabled") === null);
  idle.click();
  const busy = one(m.root, /^Apply choices$/);
  assert.ok(busy.getAttribute("aria-busy") === "true" && busy.getAttribute("aria-disabled") === "true");
  assert.ok(!busy.hasAttribute("disabled"), "tidak boleh disabled: fokus jatuh ke body");
  release();
  await tick();
  // Balasan IPC belum berarti hasil: tetap sibuk sampai engine mengubah konflik.
  const waiting = one(m.root, /^Apply choices$/);
  assert.ok(waiting.getAttribute("aria-busy") === "true");
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = { type: "conflict", entries: ["b.txt"] };
  m.panel.update(s2);
  one(m.root, /^Skip$/).click();
  const done = one(m.root, /^Apply choices$/);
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
    one(m.root.querySelector(`[data-zone="${PC}"]`), /^Select$/).click();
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
test("incoming offers show file size and remaining time from the monotonic clock", async () => {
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
    assert.equal(txt(li().querySelector("[data-size]")), "Size: 150.0 MB");
    assert.match(txt(li().querySelector("[data-deadline]")), /about 42 seconds/);
    const offer = m.s.transfers[0].offer;
    const partial = () => m.ipc.emit("tetituts://transfer", { type: "transfer", offer, done: 0, total: m.s.transfers[0].total, state: { type: "offered" } });
    mono += 12_000; // tanpa snapshot baru (event parsial saja): dihitung turun dari jam monoton UI
    partial();
    assert.match(txt(li().querySelector("[data-deadline]")), /about 30 seconds/);
    // Snapshot baru dari engine menyetel ulang sisa waktu.
    const s2 = structuredClone(m.s);
    s2.transfers[0].answer_in_ms = 20_000;
    m.panel.update(s2);
    assert.match(txt(li().querySelector("[data-deadline]")), /about 20 seconds/);
    // Event transfer parsial membawa nilai lama: tidak menyetel ulang.
    mono += 5_000;
    partial();
    assert.match(txt(li().querySelector("[data-deadline]")), /about 15 seconds/);
    mono += 20_000;
    partial();
    assert.match(txt(li().querySelector("[data-deadline]")), /Time to respond is almost up/);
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
    assert.equal(txt(empty.root.querySelector("[data-size]")), "Size: 0 B");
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

test("a conflict has its own countdown, notifies once and takes priority close to expiry", async () => {
  let now = 0;
  const m = await open(withTransfer({ type: "offered" }, { direction: "receive", answer_in_ms: 8000 }), {}, { now: () => now });
  try {
    const notices = [];
    m.ctx.notify = (message, opts) => notices.push({ message, opts });
    m.root.hidden = true;
    const snapshot = structuredClone(m.s);
    const conflict = snapshot.transfers[0];
    conflict.state = { type: "conflict", entries: ["b.txt"] };
    conflict.answer_in_ms = 300000;
    m.panel.update(snapshot);
    assert.match(txt(m.root.querySelector("[data-deadline]")), /Resolve names in about 5 min/);
    now += 15000;
    m.panel.update(structuredClone(snapshot));
    assert.match(txt(m.root.querySelector("[data-deadline]")), /Resolve names in about 4 min 45 sec/);
    now += 275000;
    m.panel.update(structuredClone(snapshot));
    assert.match(txt(m.root.querySelector("[data-deadline]")), /Resolve names in about 10 seconds/);
    snapshot.transfers[0].state.entries = ["remaining.txt"];
    now += 5000;
    m.panel.update(structuredClone(snapshot));
    assert.match(txt(m.root.querySelector("[data-deadline]")), /Resolve names in about 5 seconds/);
    assert.equal(notices.length, 1);
    assert.deepEqual(notices[0].opts, { panel: "transfer", label: "View transfer", offer: OFFER });
    assert.match(notices[0].message, /Resolve file names/);
    snapshot.transfers.unshift({ ...m.s.transfers[0], offer: RECV, answer_in_ms: 15000 });
    m.panel.update(snapshot);
    assert.equal(m.root.querySelector("[data-awaiting]").getAttribute("data-transfer"), OFFER);
  } finally {
    m.panel.unmount();
  }
});

for (const [end, reason] of [
  [{ type: "cancelled" }, /Canceled the transfer of 1 remaining item/],
  [{ type: "failed", why: "conflict_timeout" }, /Time expired before 1 remaining item/],
  [{ type: "failed", why: "no_space" }, /Free up disk space, then resend the remaining item/],
]) {
  test(`partial results remain visible after ${end.why ?? end.type} and reveal the saved file`, async () => {
    const partial = { total: 2, entries: [{ entry: "a.txt", outcome: { type: "published", renamed: "a2.txt" } }] };
    const m = await open(withTransfer({ type: "conflict", entries: ["b.txt"] }, { direction: "receive", can_reveal: true, partial }));
    assert.match(txt(m.root.querySelector("[data-status]")), /Saved 1 of 2 items/);
    const stopped = structuredClone(m.s);
    stopped.transfers[0].state = end;
    stopped.transfers[0].partial.unfinished = ["b.txt"];
    m.panel.update(stopped);
    const status = txt(m.root.querySelector("[data-status]"));
    assert.match(status, /Saved 1 of 2 items/);
    assert.match(status, reason);
    assert.match(txt(m.root.querySelector("[data-results]")), /a.txt: Saved as a2.txt/);
    assert.match(txt(m.root.querySelector("[data-results]")), /b.txt: Not saved/);
    assert.equal(m.root.querySelector("[data-deadline]"), null);
    assert.equal(m.root.querySelector("[data-conflicts]"), null);
    one(m.root, /^Show files$/).click();
    await tick();
    assert.deepEqual(m.ipc.calls().filter(c => c.cmd === "transfer_reveal").map(c => c.args), [{ offer: OFFER }]);
    m.panel.unmount();
  });
}

test("a receiver drag requires motion with the button held and a current published receipt", async () => {
  const done = { type: "done", entries: [
    { entry: "a.txt", outcome: { type: "published", renamed: "a (2).txt" } },
    { entry: "b.txt", outcome: { type: "skipped" } },
  ] };
  const m = await open(s => {
    withTransfer(done, { direction: "receive", can_drag: true })(s);
    s.settings.experimental.drag_native = true;
  });
  const handles = () => m.root.querySelectorAll("[data-drag-copy]");
  assert.equal(handles().length, 1);
  const handle = handles()[0];
  const down = () => handle.dispatch("pointerdown", { pointerId: 1, button: 0, clientX: 2, clientY: 2 });
  const move = (x, buttons = 1) => handle.dispatch("pointermove", { pointerId: 1, buttons, clientX: x, clientY: 2 });
  const calls = () => m.ipc.calls().filter(c => c.cmd === "transfer_drag");
  down(); move(3); handle.dispatch("pointercancel"); move(80);
  down(); move(14, 0); move(44);
  assert.equal(calls().length, 0);
  down(); move(14); move(49);
  assert.deepEqual(calls().map(c => c.args), [{ offer: OFFER, peer: m.s.transfers[0].peer, entry: "a (2).txt" }]);
  await tick();
  m.ipc.emit("tetituts://transfer", { offer: OFFER, state: { type: "running" } });
  assert.equal(handles().length, 0);
  m.s.settings.experimental.drag_native = false;
  m.panel.update(m.s);
  assert.equal(handles().length, 0);
  m.panel.unmount();
});

test("WebKit can repeat a drag without pointerdown and never starts two copies for one press", async () => {
  const done = { type: "done", entries: [{ entry: "a.txt", outcome: { type: "published", renamed: "résumé #2.txt" } }] };
  const m = await open(s => {
    withTransfer(done, { direction: "receive", can_drag: true })(s);
    s.settings.experimental.drag_native = true;
  });
  const doc = m.root.ownerDocument;
  const handle = m.root.querySelector("[data-drag-copy]");
  assert.equal(handle.getAttribute("aria-label"), "Drag to copy résumé #2.txt");
  const start = { pointerId: 2, button: 0, clientX: 10, clientY: 60 };
  const motion = { pointerId: 2, buttons: 1, clientX: 26, clientY: 58 };
  const down = () => handle.dispatch("mousedown", start);
  const move = () => doc.dispatch("mousemove", motion);
  const copies = () => m.ipc.calls().filter(c => c.cmd === "transfer_drag");
  handle.dispatch("pointerdown", start);
  down();
  handle.dispatch("pointermove", motion);
  move();
  assert.equal(copies().length, 1);
  down(); doc.dispatch("mouseup"); move();
  down(); doc.dispatch("keydown", { key: "Escape" }); move();
  down(); doc.dispatch("mousedown", { target: m.root }); move();
  down(); doc.visibilityState = "hidden"; doc.dispatch("visibilitychange"); move();
  doc.visibilityState = "visible";
  down(); doc.dispatch("mousemove", { ...motion, buttons: 0 }); move();
  handle.dispatch("mousedown", { ...start, button: 2 }); move();
  down(); doc.dispatch("mousemove", { ...motion, clientX: 11 });
  assert.equal(copies().length, 1);
  move(); move();
  down(); move();
  assert.deepEqual(copies().map(c => c.args.entry), Array(3).fill("résumé #2.txt"));
  down();
  m.panel.unmount();
  move();
  assert.equal(copies().length, 3);
  for (const type of ["mouseup", "mousemove", "keydown"]) assert.equal(doc.listeners.get(type)?.size ?? 0, 0);
});

test("show in folder keeps the requested saved name, filter and focus while the file manager is busy", async () => {
  await withDetachFocus(async () => {
    const pending = [];
    const entries = Array.from({ length: 28 }, (_, i) => ({
      entry: `item-${i}.txt`, outcome: i === 26 ? { type: "published", renamed: "copié #27.txt" }
        : { type: i === 0 ? "published" : "skipped" },
    }));
    const m = await open(withTransfer({ type: "done", entries }, { direction: "receive", can_reveal: true }), {
      transfer_reveal: args => new Promise(resolve => pending.push({ args, resolve })),
    });
    assert.match(txt(m.root), /Received via Office PC/);
    const buttons = () => m.root.querySelectorAll("[data-show-entry]");
    const search = () => m.root.querySelector('[aria-label="Find in transfer results"]');
    assert.equal(buttons().length, 1);
    const old = buttons()[0];
    assert.equal(old.getAttribute("aria-label"), "Show in folder · item-0.txt");
    search().value = "copié";
    search().dispatch("input");
    old.click();
    assert.equal(pending.length, 0);
    assert.equal(buttons().length, 1);
    const selected = buttons()[0];
    assert.equal(selected.getAttribute("aria-label"), "Show in folder · copié #27.txt");
    selected.focus();
    selected.click();
    selected.click();
    assert.equal(buttons()[0].getAttribute("aria-busy"), "true");
    assert.equal(buttons()[0].getAttribute("aria-label"), "Locating… · copié #27.txt");
    assert.equal(m.doc.activeElement, buttons()[0]);
    assert.equal(one(m.root, /^Show files$/).getAttribute("aria-disabled"), "true");
    one(m.root, /^Show files$/).click();
    buttons()[0].click();
    assert.deepEqual(pending.map(p => p.args), [{ offer: OFFER, entry: "copié #27.txt" }]);
    pending[0].resolve();
    await tick();
    assert.equal(search().value, "copié");
    assert.equal(m.doc.activeElement, buttons()[0]);
    assert.equal(buttons()[0].hasAttribute("aria-busy"), false);
    one(m.root, /^Show files$/).click();
    assert.deepEqual(pending[1].args, { offer: OFFER });
    assert.equal(buttons()[0].getAttribute("aria-disabled"), "true");
    pending[1].resolve();
    await tick();
    m.panel.unmount();
  });
});

test("show files sends one request and ignores replies for retired transfers", async () => {
  await withDetachFocus(async () => {
    const pending = [];
    const done = { type: "done", entries: [{ entry: "a.txt", outcome: { type: "published" } }] };
    const m = await open(withTransfer(done, { direction: "receive", can_reveal: true }), {
      transfer_reveal: args => new Promise((resolve, reject) => pending.push({ args, resolve, reject })),
    });
    const first = one(m.root, /^Show files$/);
    const name = m.s.transfers[0].label;
    assert.equal(first.getAttribute("aria-label"), `Show files · ${name}`);
    first.focus();
    first.click();
    first.click();
    const busy = one(m.root, /^Locating files/);
    assert.equal(busy.getAttribute("aria-label"), `Locating files… · ${name}`);
    assert.equal(busy.getAttribute("aria-busy"), "true");
    assert.equal(m.root.ownerDocument.activeElement, busy);
    busy.click();
    assert.deepEqual(pending.map(p => p.args), [{ offer: OFFER }]);
    pending[0].reject(new Error("File manager unavailable"));
    await tick();
    assert.match(txt(m.root), /File manager unavailable/);
    one(m.root, /^Show files$/).click();
    assert.equal(pending.length, 2);
    const transfer = m.s.transfers[0];
    m.panel.update({ ...m.s, transfers: [] });
    m.panel.update({ ...m.s, transfers: [{ ...transfer, label: "new.txt" }] });
    pending[1].reject(new Error("Error for a previous transfer"));
    await tick();
    assert.doesNotMatch(txt(m.root), /Error for a previous transfer|File manager unavailable/);
    one(m.root, /^Show files$/).click();
    pending[2].resolve();
    await tick();
    assert.equal(one(m.root, /^Show files$/).hasAttribute("aria-busy"), false);
    m.panel.unmount();
  });
});

test("transfer masuk selesai menampilkan berkasnya di folder tempat ia disimpan", async () => {
  const done = { type: "done", entries: [{ entry: "a.txt", outcome: { type: "published", renamed: null } }] };
  const saved = { direction: "receive", can_reveal: true };
  const m = await open(withTransfer(done, saved));
  one(m.root, /^Show files$/).click();
  await tick();
  // Tawaran ini yang dikirim, bukan folder dari pengaturan saat ini.
  assert.deepEqual(m.ipc.calls().filter((c) => c.cmd === "transfer_reveal").map((c) => c.args), [{ offer: OFFER }]);
  const fail = await open(withTransfer(done, saved), { transfer_reveal: () => { throw { code: "buka_folder_gagal", message: "Folder berkas ini tidak ditemukan lagi." }; } });
  one(fail.root, /^Show files$/).click();
  await tick();
  assert.match(txt(fail.root.querySelector("[data-note]")), /tidak ditemukan lagi/);
  // Kiriman keluar, papan klip/relay tanpa can_reveal, dan tanpa entri tersimpan: tanpa tombol.
  for (const [st, extra] of [
    [done, { ...saved, direction: "send" }],
    [done, { direction: "receive" }],
    [{ type: "done", entries: [{ entry: "a", outcome: { type: "skipped" } }] }, saved],
  ]) {
    const o = await open(withTransfer(st, extra));
    assert.equal(buttons(o.root, /^Show files$/).length, 0, JSON.stringify(extra));
  }
});

test("pilihan konflik terkunci sampai engine mengubah konflik, bukan sampai balasan IPC", async () => {
  let release;
  let sent = 0;
  const conflict = withTransfer({ type: "conflict", entries: ["a.txt", "b.txt"] }, { direction: "receive" });
  const m = await open(conflict, { transfer_resolve: () => { sent++; return new Promise((r) => { release = r; }); } });
  const locked = () => one(m.root, /^Skip all$/).getAttribute("aria-disabled") === "true";
  one(m.root, /^Skip all$/).click();
  one(m.root, /^Apply choices$/).click();
  await tick();
  one(m.root, /^Try same names again$/).click();
  one(m.root.querySelector('li[data-entry="a.txt"]'), /^Try same name again$/).click();
  for (const e of ["a.txt", "b.txt"]) {
    assert.match(txt(m.root.querySelector(`li[data-entry="${e}"]`)), /Choice: skip/, e);
  }
  assert.ok(locked());
  assert.ok(m.root.querySelector('li[data-entry="a.txt"]').querySelector("input").hasAttribute("readonly"));
  // Balasan IPC tiba lebih dulu: masih terkunci, karena hasil engine belum terlihat.
  release();
  await tick();
  assert.ok(locked(), "balasan IPC bukan hasil resolusi");
  one(m.root, /^Try same names again$/).click();
  one(m.root, /^Apply choices$/).click();
  await tick();
  assert.equal(sent, 1);
  assert.match(txt(m.root.querySelector('li[data-entry="a.txt"]')), /Choice: skip/);
  // Snapshot berikutnya dengan konflik yang sama: tetap terkunci; konflik berubah: terbuka.
  m.panel.update(structuredClone(m.s));
  assert.ok(locked());
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = { type: "conflict", entries: ["b.txt"] };
  m.panel.update(s2);
  assert.equal(one(m.root.querySelector('li[data-entry="b.txt"]'), /^Skip$/).getAttribute("aria-disabled"), null);
  m.panel.unmount();
  // Perintah ditolak: langsung terbuka lagi.
  const bad = await open(conflict, { transfer_resolve: () => { throw { code: "x", message: "rejected" }; } });
  one(bad.root, /^Skip all$/).click();
  one(bad.root, /^Apply choices$/).click();
  await tick();
  assert.equal(one(bad.root, /^Skip all$/).getAttribute("aria-disabled"), null);
  bad.panel.unmount();
});

test("fokus pindah ke sisa daftar atau judulnya saat kartu disembunyikan", async () => {
  const focused = [];
  const proto = Element.prototype;
  proto.focus = function () { focused.push(this); this.ownerDocument.activeElement = this; };
  try {
    const m = await open((s) => { s.transfers = [{ ...s.transfers[0], state: { type: "cancelled" } }]; });
    const hide = one(m.root, /^Hide$/);
    m.root.ownerDocument.activeElement = hide;
    hide.click();
    // An empty history is hidden, so focus moves to the next visible heading.
    const heading = m.root.querySelector('[id="tr-zona-judul"]');
    assert.ok(focused.at(-1) === heading, "judul daftar menerima fokus");
    assert.equal(heading.getAttribute("tabindex"), "-1");
    const m2 = await open((s) => { s.transfers = [{ ...s.transfers[0], state: { type: "failed", why: "declined" } }]; });
    const clear = one(m2.root, /^Clear history$/);
    m2.root.ownerDocument.activeElement = clear;
    clear.click();
    assert.ok(focused.at(-1) === m2.root.querySelector('[id="tr-zona-judul"]'), "Bersihkan riwayat yang hilang memindah fokus");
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
  const clear = one(m.root, /^Clear history$/);
  const section = name => m.root.querySelector(`[data-transfers="${name}"]`);
  assert.equal(section("history").hidden, false);
  assert.equal(section("active").querySelectorAll("li[data-transfer]").length, 1);
  assert.equal(section("history").querySelectorAll("li[data-transfer]").length, 2);
  one(m.root.querySelector(`[data-transfer="${"c1".repeat(16)}"]`), /^Hide$/).click();
  assert.deepEqual(shown(), ["c3".repeat(16), "c2".repeat(16)], "transfer berjalan mendahului hasil sebelumnya");
  assert.equal(buttons(m.root.querySelector(`[data-transfer="${"c3".repeat(16)}"]`), /^Hide$/).length, 0, "transfer berjalan tidak bisa disembunyikan");
  clear.click();
  assert.deepEqual(shown(), ["c3".repeat(16)]);
  assert.equal(section("history").hidden, true);
  assert.equal(section("active").hidden, false);
  assert.match(m.root.querySelector("[data-announce]").textContent, /hidden/);
  // Snapshot berikutnya tidak memunculkan kembali yang sudah disembunyikan.
  m.panel.update(structuredClone(m.s));
  assert.deepEqual(shown(), ["c3".repeat(16)]);
});

test("konflik banyak nama: pilihan untuk semua lalu Terapkan", async () => {
  const m = await open(withTransfer({ type: "conflict", entries: ["a.txt", "b.txt", "c.txt"] }, { direction: "receive" }));
  assert.match(txt(m.root), /Existing files are never replaced/);
  one(m.root, /^Skip all$/).click();
  one(m.root, /^Apply choices$/).click();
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
  one(zone, /^Manage access$/).click();
  assert.deepEqual(shown, ["devices"]);
  assert.equal(buttons(m.root.querySelector(`[data-zone="${PC}"]`), /^Manage access$/).length, 0);
});

test("offline recipients link to the right device without sending or hiding a working relay", async () => {
  await withDetachFocus(async () => {
    const shown = [];
    const m = await open(s => {
      s.peers = s.peers.filter(p => p.id === MAC);
      s.me.controller = false;
      s.roster = [];
    }, {}, { show: (...args) => shown.push(args) });
    await m.drops[0](["/example/report.pdf"]);
    const zone = () => m.root.querySelector(`[data-zone="${MAC}"]`);
    const openDevice = one(zone(), /^Open Devices$/);
    assert.equal(m.doc.activeElement, openDevice);
    assert.match(openDevice.getAttribute("aria-label"), /Open Devices.*Mac Mini/);
    const prompt = m.root.querySelector("[data-drop-msg]");
    assert.match(prompt.textContent, /Connect a computer/);
    assert.ok(one(zone(), /^Select$/).hasAttribute("disabled"));
    openDevice.click();
    assert.deepEqual(shown, [["devices", { device: MAC }]]);
    assert.equal(fkEl(m, "send|confirm").getAttribute("aria-disabled"), "true");
    m.panel.update({ ...m.s, roster: [{ id: MAC, name: "Mac Mini", files_receive: true }] });
    assert.equal(m.root.querySelectorAll(`[data-zone="${MAC}"]`).length, 1);
    assert.match(txt(zone()), /Via controller/);
    assert.equal(buttons(zone(), /^Open Devices$/).length, 0);
    assert.equal(one(zone(), /^Select$/).hasAttribute("disabled"), false);
    assert.equal(m.doc.activeElement, one(zone(), /^Select$/));
    assert.match(prompt.textContent, /Select a target computer/);
    m.panel.update(m.s);
    assert.equal(m.doc.activeElement, one(zone(), /^Open Devices$/));
    assert.match(prompt.textContent, /Connect a computer/);
    assert.equal(m.ipc.calls().filter(c => c.cmd === "files_send").length, 0);
    m.panel.unmount();
  });
});

test("kunci konflik dilepas setelah batas waktu bila engine tidak mengubah apa pun", async () => {
  const realST = globalThis.setTimeout;
  const pending = [];
  globalThis.setTimeout = (fn, ms, ...a) => { if (ms === 5000) { pending.push(fn); return { unref() {} }; } return realST(fn, ms, ...a); };
  try {
    const m = await open(withTransfer({ type: "conflict", entries: ["a.txt"] }, { direction: "receive" }), { transfer_resolve: () => undefined });
    one(m.root, /^Skip$/).click();
    one(m.root, /^Apply choices$/).click();
    await tick();
    assert.equal(one(m.root, /^Skip$/).getAttribute("aria-disabled"), "true");
    assert.equal(pending.length, 1);
    pending[0](); // mis. engine menolak semua nama lewat Notice: konflik tetap sama
    assert.equal(one(m.root, /^Skip$/).getAttribute("aria-disabled"), null);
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
    const busy = () => one(m.root, /^Apply choices$/).getAttribute("aria-busy") === "true";
    one(m.root, /^Skip$/).click();
    one(m.root, /^Apply choices$/).click();
    await tick();
    assert.equal(timers.length, 0, "batas waktu baru dimulai setelah engine menerima perintah");
    pending[0].res();
    await tick();
    assert.equal(timers.length, 1);
    timers[0](); // engine tidak mengubah apa pun: kunci dilepas
    assert.ok(!busy());
    one(m.root, /^Try same name again$/).click();
    one(m.root, /^Apply choices$/).click();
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
  one(m.root, /^Hide$/).click();
  assert.equal(m.root.querySelectorAll("li[data-transfer]").length, 0);
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = { type: "offered" };
  m.panel.update(s2);
  const li = m.root.querySelector("li[data-awaiting]");
  assert.ok(li, "tawaran aktif dengan ID lama tampil");
  one(li, /^Accept$/);
  m.panel.unmount();
});

test("snapshot yang tertunda tidak memperpanjang hitung mundur tawaran yang sama", async () => {
  let mono = 0;
  const m = await open((s) => { s.transfers = [{ ...s.transfers[1], state: { type: "offered" }, answer_in_ms: 20_000 }]; }, {}, { now: () => mono });
  const deadline = () => txt(m.root.querySelector("[data-deadline]"));
  assert.match(deadline(), /about 20 seconds/);
  mono += 5_000;
  const late = structuredClone(m.s);
  late.transfers[0].answer_in_ms = 24_000; // dibangun lebih awal, tiba terlambat
  m.panel.update(late);
  assert.match(deadline(), /about 15 seconds/);
  m.panel.unmount();
});

test("event parsial yang mengubah keadaan mencabut can_reveal sampai snapshot penuh", async () => {
  const done = (entry) => ({ type: "done", entries: [{ entry, outcome: { type: "published", renamed: null } }] });
  const m = await open(withTransfer(done("lama.txt"), { direction: "receive", can_reveal: true }));
  assert.equal(buttons(m.root, /^Show files$/).length, 1);
  const offer = m.s.transfers[0].offer;
  const total = m.s.transfers[0].total;
  // ID dipakai ulang: accepted lalu done untuk berkas baru, sebelum snapshot penuh tiba.
  m.ipc.emit("tetituts://transfer", { type: "transfer", offer, done: 0, total, state: { type: "accepted" } });
  m.ipc.emit("tetituts://transfer", { type: "transfer", offer, done: total, total, state: done("baru.txt") });
  assert.equal(buttons(m.root, /^Show files$/).length, 0, "belum dikonfirmasi snapshot penuh");
  const s2 = structuredClone(m.s);
  s2.transfers[0].state = done("baru.txt");
  s2.transfers[0].can_reveal = true;
  m.panel.update(s2);
  assert.equal(buttons(m.root, /^Show files$/).length, 1);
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
    one(m.root, /^Skip$/).click();
    one(m.root, /^Apply choices$/).click();
    // Konflik berubah (engine) sebelum balasan pertama: kunci lepas, kirim pilihan kedua.
    const s2 = structuredClone(m.s);
    s2.transfers[0].state = { type: "conflict", entries: ["b.txt"] };
    m.panel.update(s2);
    one(m.root, /^Skip$/).click();
    one(m.root, /^Apply choices$/).click();
    pending[1].rej({ code: "x", message: "ditolak engine" });
    await tick();
    assert.match(txt(m.root.querySelector("[data-note]")), /Failed: ditolak engine/);
    pending[0].res();
    await tick();
    assert.match(txt(m.root.querySelector("[data-note]")), /Failed: ditolak engine/, "pesan terbaru dipertahankan");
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
  one(m.root, /^Hide$/).click();
  assert.equal(m.root.querySelectorAll("li[data-transfer]").length, 0);
  const offer = m.s.transfers[0].offer;
  m.ipc.emit("tetituts://transfer", { type: "transfer", offer, done: 0, total: 1, state: { type: "accepted" } });
  const s2 = structuredClone(m.s);
  s2.transfers[0] = { ...s2.transfers[0], label: "baru.txt", state: done("baru.txt"), can_reveal: true };
  m.panel.update(s2);
  assert.match(txt(m.root.querySelector("li[data-transfer]")), /baru\.txt/);
  // Snapshot berikutnya yang sama dengan saat disembunyikan tetap tersembunyi.
  one(m.root, /^Hide$/).click();
  m.panel.update(structuredClone(s2));
  assert.equal(m.root.querySelectorAll("li[data-transfer]").length, 0);
  m.panel.unmount();
});

test("event parsial pemakaian ulang mencabut Tampilkan berkas kartu lama yang masih terlihat", async () => {
  const done = { type: "done", entries: [{ entry: "lama.txt", outcome: { type: "published", renamed: null } }] };
  const m = await open(withTransfer(done, { direction: "receive", can_reveal: true }));
  assert.equal(buttons(m.root, /^Show files$/).length, 1);
  m.ipc.emit("tetituts://transfer", { type: "transfer", offer: m.s.transfers[0].offer, done: 0, total: 1, state: { type: "accepted" } });
  assert.equal(buttons(m.root, /^Show files$/).length, 0);
  m.panel.unmount();
});

test("transfer baru dengan ID, nama, dan hasil sama (ukuran beda) tidak tetap tersembunyi", async () => {
  const done = { type: "done", entries: [{ entry: "laporan.txt", outcome: { type: "published", renamed: null } }] };
  const m = await open((s) => { s.transfers = [{ ...s.transfers[1], label: "laporan.txt", total: 8, done: 8, state: done }]; });
  one(m.root, /^Hide$/).click();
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
  assert.equal(buttons(m.root, /^Show files$/).length, 0, "tombol lama tidak kembali");
  m.ipc.emit("tetituts://transfer", { type: "transfer", offer, done: 1, total: 1, state: done("baru.txt") });
  assert.doesNotMatch(txt(m.root.querySelector("li[data-transfer]")), /baru\.txt/, "hasil baru tidak di bawah judul lama");
  // Snapshot engine yang memuat transfer baru melepas penahanan.
  const s2 = structuredClone(old);
  s2.transfers[0] = { ...s2.transfers[0], label: "baru.txt", state: done("baru.txt"), can_reveal: true };
  m.panel.update(s2);
  assert.match(txt(m.root.querySelector("li[data-transfer]")), /baru\.txt/);
  assert.equal(buttons(m.root, /^Show files$/).length, 1);
  m.panel.unmount();
});

// ---- audit UI/UX 3 ----
test("konflik: aria-pressed menandai pilihan tiap nama dan pindah saat pilihan diganti", async () => {
  const m = await open(withTransfer({ type: "conflict", entries: ["a.txt", "b.txt"] }, { direction: "receive" }));
  const row = (e) => m.root.querySelector(`li[data-entry="${e}"]`);
  const pressed = (e) => Object.fromEntries(["Rename", "Skip", "Try same name again"].map((t) => [t, one(row(e), new RegExp(`^${t}$`)).getAttribute("aria-pressed")]));
  const none = { Rename: "false", Skip: "false", "Try same name again": "false" };
  assert.deepEqual(pressed("a.txt"), none);
  one(row("a.txt"), /^Skip$/).click();
  assert.deepEqual(pressed("a.txt"), { ...none, Skip: "true" });
  assert.deepEqual(pressed("b.txt"), none, "pilihan satu nama tidak menandai nama lain");
  one(row("a.txt"), /^Try same name again$/).click();
  assert.deepEqual(pressed("a.txt"), { ...none, "Try same name again": "true" });
  // Rename tanpa nama ditolak: tidak ada yang tertandai sebagai pilihan rename.
  one(row("b.txt"), /^Rename$/).click();
  assert.equal(pressed("b.txt").Rename, "false");
  const input = row("b.txt").querySelector("input");
  input.value = "c.txt";
  input.dispatch("input");
  one(row("b.txt"), /^Rename$/).click();
  assert.deepEqual(pressed("b.txt"), { ...none, Rename: "true" });
  m.panel.unmount();
});

test("clipboard scope distinguishes permissions from delivery, pairing and compatibility", async () => {
  const { clipboardSummary } = await lib("sharing");
  const { s } = derive();
  const p = s.peers[0];
  p.caps.push("clip_mesh");
  s.me.controller = false;
  s.focus = { mode: "local" };
  assert.equal(clipboardSummary(s), "Both ways · MacBook Ahmad ↔ Office PC");
  p.their_perms.clip_write = false;
  assert.equal(clipboardSummary(s), "Receive only · MacBook Ahmad ← Office PC");
  p.their_perms.clip_write = true;
  p.caps = ["clip_files"];
  assert.match(clipboardSummary(s), /supports clipboard text/);
  p.pending_pair = true;
  assert.match(clipboardSummary(s), /No paired computer is connected/);
  p.pending_pair = false;
  p.caps = ["clip_text", "clip_mesh"];
  s.peers.push({ ...p, id: X });
  assert.match(clipboardSummary(s), /Office PC · ID 33333333, Office PC · ID 44444444/);
  s.clipboard.paused = true;
  assert.match(clipboardSummary(s), /Sharing paused.*stay local/);
  assert.doesNotMatch(clipboardSummary(s), /Office PC/);
});

test("idle clipboard identifies the local and remote fixes for both directions", async () => {
  const routes = [];
  const m = await open(s => {
    s.clipboard.status = "idle";
    s.peers[0].my_perms.clip_read = false;
    s.peers[0].my_perms.clip_write = false;
  }, {}, { show: (...args) => routes.push(args) });
  const row = () => m.root.querySelector(`[data-clip-peer="${PC}"]`);
  assert.match(txt(row()), /Allow Office PC to read this clipboard.*Allow Office PC to write to this clipboard/);
  assert.doesNotMatch(txt(m.root.querySelector("[data-clip-status]")), /enabled|sent|delivered/i);
  fkEl(m, `c|fix|read|${PC}`).click();
  fkEl(m, `c|fix|write|${PC}`).click();
  assert.deepEqual(routes, [
    ["devices", { clipboardFor: PC, direction: "read" }],
    ["devices", { clipboardFor: PC, direction: "write" }],
  ]);
  const peer = m.s.peers[0];
  peer.my_perms.clip_read = peer.my_perms.clip_write = true;
  peer.their_perms.clip_write = peer.their_perms.clip_read = false;
  m.panel.update(m.s);
  assert.match(txt(row()), /On Office PC, allow MacBook Ahmad to write.*On Office PC, allow MacBook Ahmad to read/);
  assert.equal(row().querySelectorAll("button").length, 1);
  peer.their_perms.clip_write = peer.their_perms.clip_read = true;
  m.panel.update(m.s);
  assert.match(txt(row()), /Send · Allowed.*Receive · Allowed.*may require an update/);
  assert.equal(fkEl(m, `c|send|${PC}`).getAttribute("aria-disabled"), null);
  peer.caps.push("clip_mesh");
  m.panel.update(m.s);
  assert.doesNotMatch(txt(row()), /may require an update/);
  peer.pending_pair = true;
  m.panel.update(m.s);
  assert.match(txt(row()), /Finish pairing/);
  fkEl(m, `c|send|${PC}`).click();
  assert.equal(m.ipc.calls().filter(c => c.cmd === "clipboard_send").length, 0);
});

test("clipboard navigation keeps its target while per-direction access changes", async () => {
  const m = await open();
  const title = m.root.querySelector("[data-clipboard-title]");
  assert.equal(title.getAttribute("tabindex"), "-1");
  assert.equal(m.root.querySelector("[data-clipboard]").getAttribute("aria-labelledby"), title.getAttribute("id"));
  const allowed = () => m.root.querySelector(`[data-clip-peer="${PC}"]`).querySelectorAll("[data-allowed]").map(el => el.textContent);
  assert.deepEqual(allowed(), ["Send · Allowed", "Receive · Allowed"]);
  m.s.peers[0].my_perms.clip_read = false;
  m.panel.update(m.s);
  assert.deepEqual(allowed(), ["Receive · Allowed"]);
  m.s.peers = [];
  m.panel.update(m.s);
  assert.equal(m.root.querySelector("[data-clipboard-title]"), title);
  m.panel.unmount();
});

test("the automatic clipboard notice follows effective outgoing text access", async () => {
  const m = await open();
  const notice = m.root.querySelector('[class="clip-auto"]');
  const peer = m.s.peers[0];
  const check = visible => {
    m.panel.update(m.s);
    assert.equal(notice.hidden, !visible);
  };
  check(false);
  peer.caps.push("clip_mesh");
  check(true);
  peer.my_perms.clip_write = false;
  check(true);
  peer.their_perms.clip_write = false;
  check(false);
  peer.their_perms.clip_write = true;
  peer.caps = ["clip_files"];
  check(false);
  peer.caps.push("clip_text");
  check(false);
  peer.caps.push("clip_mesh");
  check(true);
  m.s.clipboard.paused = true;
  check(false);
  m.panel.unmount();
});

test("clipboard controls track local desktop access without blocking ordinary file transfers", async t => {
  const m = await open(s => {
    s.clipboard.status = "idle";
    s.backends = { session: "wayland", caps: ["clip_text", "clip_mesh", "file_send"] };
    s.peers[0].caps.push("clip_mesh");
  });
  t.after(() => m.panel.unmount());
  const send = () => fkEl(m, `c|send|${PC}`);
  const old = send();
  const status = m.root.querySelector("[data-clip-status]");
  const automatic = m.root.querySelector('[class="clip-auto"]');
  const message = m.root.querySelector("[data-clip-msg]");
  const sent = () => m.ipc.calls().filter(c => c.cmd === "clipboard_send");
  assert.equal(old.getAttribute("aria-disabled"), null);
  m.s.backends.caps = ["clip_mesh", "file_send"];
  m.panel.update(m.s);
  assert.match(status.textContent, /unavailable on this computer.*Wayland/);
  assert.ok(automatic.hidden);
  assert.equal(send().getAttribute("aria-disabled"), "true");
  assert.ok(!fkEl(m, `z:${PC}|pick`).hasAttribute("disabled"));
  old.click();
  send().click();
  assert.equal(sent().length, 0);
  assert.match(message.textContent, /unavailable on this computer/);
  m.s.backends.caps.push("clip_text");
  m.panel.update(m.s);
  assert.equal(message.textContent, "");
  assert.match(status.textContent, /Both ways · MacBook Ahmad ↔ Office PC/);
  assert.ok(!automatic.hidden);
  send().click();
  assert.equal(sent().length, 1);
});

test("manual clipboard sends require a shared format and a compatible role for older peers", async t => {
  const m = await open(s => {
    s.me.controller = false;
    s.backends = { session: "windows", caps: ["clip_text", "clip_mesh"] };
    s.peers[0].caps = ["clip_files", "clip_mesh"];
  });
  t.after(() => m.panel.unmount());
  const send = () => fkEl(m, `c|send|${PC}`);
  const sent = () => m.ipc.calls().filter(c => c.cmd === "clipboard_send");
  assert.equal(send().getAttribute("aria-disabled"), "true");
  send().click();
  m.s.peers[0].caps = ["clip_text"];
  m.panel.update(m.s);
  assert.match(send().getAttribute("aria-label"), /controller/);
  send().click();
  assert.equal(sent().length, 0);
  m.s.me.controller = true;
  m.panel.update(m.s);
  assert.equal(send().getAttribute("aria-disabled"), null);
  m.s.me.controller = false;
  m.s.peers[0].caps.push("clip_mesh");
  m.s.backends.caps = ["clip_text"];
  m.panel.update(m.s);
  assert.equal(send().getAttribute("aria-disabled"), "true");
  m.s.backends.caps.push("clip_mesh");
  m.panel.update(m.s);
  send().click();
  assert.equal(sent().length, 1);
});

test("clipboard file permissions are directional and cannot block negotiated text", async t => {
  const m = await open(s => {
    s.backends = { session: "windows", caps: ["clip_mesh", "clip_text", "clip_files"] };
    s.peers[0].caps = ["clip_mesh", "clip_text", "clip_files"];
  });
  t.after(() => m.panel.unmount());
  const [peer] = m.s.peers;
  const send = () => fkEl(m, `c|send|${PC}`);
  const row = () => txt(m.root.querySelector(`[data-clip-peer="${PC}"]`));
  for (const [perms, key, direction] of [
    [peer.my_perms, "files_send", "Send"],
    [peer.their_perms, "files_receive", "Send"],
    [peer.my_perms, "files_receive", "Receive"],
    [peer.their_perms, "files_send", "Receive"],
  ]) {
    perms[key] = false;
    m.s.backends.caps = ["clip_mesh", "clip_text", "clip_files"];
    m.panel.update(m.s);
    assert.match(row(), new RegExp(direction + " · Text only"));
    assert.equal(send().getAttribute("aria-disabled"), null);
    m.s.backends.caps = ["clip_mesh", "clip_files"];
    m.panel.update(m.s);
    assert.equal(send().getAttribute("aria-disabled"), direction === "Send" ? "true" : null);
    perms[key] = true;
  }
});

test("late picker and clipboard replies cannot affect an unmounted Sharing panel", async () => {
  let finishPick, failPause;
  let refreshes = 0;
  const m = await open(undefined, {
    pick_send_files: () => new Promise(resolve => { finishPick = resolve; }),
    clipboard_pause: () => new Promise((_, reject) => { failPause = reject; }),
  }, { refreshClipboard() { refreshes++; } });
  const picking = m.panel.showPicker();
  const pausing = m.panel.toggleClipboard();
  assert.equal(refreshes, 1);
  m.root.hidden = true;
  m.panel.unmount();
  finishPick(["/example/late.pdf"]);
  failPause(new Error("Late failure"));
  await Promise.all([picking, pausing]);
  assert.equal(refreshes, 1);
  assert.deepEqual(m.notes, []);
  assert.equal(m.root.children.length, 0);
  assert.equal(m.drops.length, 0);
});

test("a stalled clipboard command permits a manual retry and ignores its late reply", async t => {
  const pending = [];
  const wait = () => new Promise((resolve, reject) => pending.push({ resolve, reject }));
  let read;
  const m = await open(s => { s.clipboard.status = "idle"; }, { clipboard_pause: wait, clipboard_send: wait }, {
    state: { refresh: () => new Promise(resolve => { read = () => { m.panel.update(structuredClone(m.s)); resolve(); }; }) },
  });
  t.after(() => m.panel.unmount());
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const info = () => txt(m.root.querySelector("[data-clip-msg]"));
  const send = () => fkEl(m, `c|send|${PC}`);
  const pause = () => fkEl(m, "c|pause");
  send().click();
  t.mock.timers.tick(8000);
  assert.match(info(), /not confirmed.*Check the destination/);
  assert.equal(pending.length, 1);
  send().click();
  pending[0].reject(Error("old send"));
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(send().getAttribute("aria-disabled"), "true");
  assert.doesNotMatch(info(), /old send/);
  pending[1].resolve();
  await new Promise(resolve => setImmediate(resolve));
  pause().click();
  t.mock.timers.tick(5000);
  assert.match(info(), /Checking clipboard status.*sensitive text/);
  assert.equal(pause().textContent, "Check status");
  pause().click();
  send().click();
  assert.equal(pending.length, 3);
  read();
  await new Promise(resolve => setImmediate(resolve));
  assert.match(info(), /status unknown.*sensitive text/i);
  assert.equal(pause().textContent, "Check status");
  assert.equal(send().getAttribute("aria-disabled"), "true");
  pause().click();
  send().click();
  read();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(pending.length, 3, "another unchanged read cannot authorize a send or another write");
  assert.equal(pause().textContent, "Check status");
  m.panel.update({ ...m.s, clipboard: { ...m.s.clipboard, paused: true } });
  assert.equal(pause().textContent, "Resume sharing");
  pause().click();
  assert.equal(pending.length, 4);
  pending[2].reject(Error("old pause"));
  await new Promise(resolve => setImmediate(resolve));
  assert.match(info(), /Waiting for clipboard status/);
  m.panel.update({ ...m.s, clipboard: { ...m.s.clipboard, paused: false } });
  pending[3].resolve();
  t.mock.timers.tick(8000);
  assert.match(pause().textContent, /Pause sharing/);
  assert.equal(info(), "");
});

test("Home and Sharing share one pause action and wait for an actual clipboard state", async () => {
  let finish;
  const requests = [];
  const m = await open(s => { s.clipboard.status = "idle"; }, {
    clipboard_pause: args => new Promise(resolve => { requests.push(args); finish = resolve; }),
  });
  const pending = m.panel.toggleClipboard();
  fkEl(m, "c|pause").click();
  fkEl(m, `c|send|${PC}`).click();
  assert.equal(m.ipc.calls().filter(c => c.cmd === "clipboard_send").length, 0);
  assert.deepEqual(requests, [{ on: true }]);
  finish();
  await pending;
  assert.match(fkEl(m, "c|pause").textContent, /^Pause sharing/);
  m.panel.update(structuredClone(m.s));
  fkEl(m, "c|pause").click();
  fkEl(m, `c|send|${PC}`).click();
  assert.equal(m.ipc.calls().filter(c => c.cmd === "clipboard_send").length, 0);
  assert.equal(requests.length, 1, "IPC acknowledgement should not enable a repeated request");
  m.s.clipboard.paused = true;
  m.panel.update(m.s);
  assert.match(fkEl(m, "c|pause").textContent, /^Resume sharing/);
  assert.match(txt(m.root.querySelector("[data-clip-status]")), /stay local/);
  m.panel.unmount();
  await m.panel.toggleClipboard();
  assert.equal(requests.length, 1);
});

test("Home file picker opens once and preserves an existing draft until review or cancellation", async () => {
  let picks = 0;
  const m = await open(undefined, { pick_send_files: () => [`/example/sample-${++picks}.pdf`] });
  const confirm = fkEl(m, "send|confirm");
  fkEl(m, `z:${PC}|pick`).click();
  await m.panel.showPicker();
  await m.panel.showPicker();
  assert.equal(picks, 1);
  assert.equal(confirm.getAttribute("aria-disabled"), "true");
  fkEl(m, `z:${PC}|pick`).click();
  assert.match(txt(m.root.querySelector("[data-send-review]")), /Office PC · Downloads.*sample-1.pdf/);
  await m.panel.showPicker();
  assert.equal(picks, 1);
  fkEl(m, "send|clear").click();
  await m.drops[0](["/example/test.pdf"]);
  assert.equal(confirm.getAttribute("aria-disabled"), "true");
  fkEl(m, `z:${PC}|pick`).click();
  confirm.click();
  await tick();
  await m.drops[0](["/example/next.pdf"]);
  confirm.click();
  assert.equal(confirm.getAttribute("aria-disabled"), "true");
  assert.deepEqual(m.ipc.calls().filter(c => c.cmd === "files_send").map(c => c.args),
    [{ peer: PC, relayed: false, paths: ["/example/test.pdf"] }]);
});

test("replacing staged files or losing permissions requires a fresh recipient choice", async () => {
  const m = await open();
  await m.drops[0](["/example/old.pdf"]);
  fkEl(m, `z:${PC}|pick`).click();
  await m.drops[0](["/example/replacement.pdf"]);
  const confirm = fkEl(m, "send|confirm");
  assert.equal(confirm.getAttribute("aria-disabled"), "true");
  fkEl(m, `z:${PC}|pick`).click();
  m.s.peers[0].their_perms.files_receive = false;
  m.panel.update(m.s);
  m.s.peers[0].their_perms.files_receive = true;
  m.panel.update(m.s);
  confirm.click();
  assert.equal(confirm.getAttribute("aria-disabled"), "true");
  assert.equal(m.ipc.calls().filter(c => c.cmd === "files_send").length, 0);
});

test("a files-only clipboard requires file permissions, not just clipboard permissions", async () => {
  const m = await open(s => {
    s.peers[0].caps = ["clip_files"];
    s.peers[0].their_perms.files_receive = false;
    s.clipboard.status = "idle";
  });
  const send = () => fkEl(m, `c|send|${PC}`);
  assert.match(send().getAttribute("aria-label"), /Allow receiving files on Office PC/);
  send().click();
  assert.equal(m.ipc.calls().filter(c => c.cmd === "clipboard_send").length, 0);
  m.s.peers[0].their_perms.files_receive = true;
  m.panel.update(m.s);
  assert.equal(send().getAttribute("aria-disabled"), null);
  assert.match(txt(m.root.querySelector("[data-clip-status]")), /supports clipboard text/);
  m.panel.unmount();
});

test("manual file review pins the delivery route, controller, session and folder", async () => {
  const via = {controller: X, session: "5"};
  const m = await open(s => { s.me.controller = false; }, {pick_send_files: () => ["/example/review.pdf"]});
  const select = () => one(m.root.querySelector('[data-zone="' + PC + '"]'), /^Select$/).click();
  const send = m.root.querySelector('[data-action="send-files"]');
  const sent = () => m.ipc.calls().filter(c => c.cmd === "files_send").map(c => c.args);
  const changed = () => {
    m.panel.update(m.s);
    assert.equal(send.getAttribute("aria-disabled"), "true");
    send.click();
    assert.deepEqual(sent(), []);
    select();
    assert.ok(!send.hasAttribute("aria-disabled"));
  };
  select();
  m.root.querySelector('[data-action="pick-files"]').click();
  await tick();
  m.s.peers[0].online = false;
  m.s.roster = [{id: PC, name: "Office PC", files_receive: true, via: {...via}}];
  changed();
  m.s.roster[0].via.session = "6";
  changed();
  m.s.roster[0].via.controller = MAC;
  changed();
  m.s.roster[0].receive_label = "New folder";
  changed();
  m.s.peers[0].online = true;
  changed();
  m.s.peers[0].online = false;
  changed();
  send.click();
  await tick();
  assert.deepEqual(sent(), [{peer: PC, paths: ["/example/review.pdf"], relayed: true, via: {controller: MAC, session: "6"},
    review: {session: "6", receive_label:"New folder"}}]);
  m.panel.unmount();
});

test("a positioned drop that misses its target cannot keep the previously selected PC", async () => {
  for (const enabled of [true, false]) {
    const m = await open(s => { s.settings.experimental.drag_native = enabled; });
    fkEl(m, `z:${PC}|pick`).click();
    m.doc.elementFromPoint = () => null;
    m.drops[0](["/tmp/one.txt"], { x: 1, y: 2 });
    assert.equal(fkEl(m, "send|confirm").getAttribute("aria-disabled"), "true");
    fkEl(m, "send|confirm").click();
    assert.equal(m.ipc.calls().filter(c => c.cmd === "files_send").length, 0);
    m.panel.unmount();
  }
});

test("a reconnected direct destination must be reviewed again and the draft survives", async t => {
  const m = await open(s => {s.peers[0].session = "9007199254740993";});
  t.after(() => m.panel.unmount());
  m.drops[0](["/example/one.txt"]);
  fkEl(m, `z:${PC}|pick`).click();
  const send = fkEl(m, "send|confirm");
  assert.ok(!send.hasAttribute("aria-disabled"));
  m.s.peers[0].session = "9007199254740994";
  m.panel.update(m.s);
  assert.equal(send.getAttribute("aria-disabled"), "true");
  send.click();
  assert.equal(m.ipc.calls().filter(c => c.cmd === "files_send").length, 0);
  assert.match(txt(m.root.querySelector("[data-send-review]")), /one.txt/);
  fkEl(m, `z:${PC}|pick`).click();
  send.click();
  await tick();
  assert.deepEqual(m.ipc.calls().filter(c => c.cmd === "files_send").map(c => c.args), [
    {peer:PC, relayed:false, paths:["/example/one.txt"], review:{session:"9007199254740994", receive_label:"Downloads"}},
  ]);
});

test("a large selection stays searchable, bounded and explicit about every item sent", async t => {
  let sent;
  const m = await open(undefined, { files_send: ({paths}) => { sent = paths; } });
  t.after(() => m.panel.unmount());
  const paths = Array.from({ length: 10000 }, (_, index) => `/reports/file-${index}.txt`);
  await m.drops[0](paths);
  const remove = () => m.root.querySelectorAll('[data-action="remove-file"]');
  const range = () => m.root.querySelector("[data-selection-range]").textContent;
  assert.equal(remove().length, 25);
  assert.equal(range(), "1–25 of 10000");
  const old = remove()[0];
  fkEl(m, "send|next").click();
  assert.equal(range(), "26–50 of 10000");
  old.click();
  assert.equal(range(), "26–50 of 10000", "a stale page cannot change the selection");
  const filter = fkEl(m, "send|filter");
  filter.value = "FILE-9900.txt";
  filter.dispatch("input");
  assert.equal(remove().length, 1);
  remove()[0].click();
  assert.equal(range(), "No matches");
  filter.value = "file-99";
  filter.dispatch("input");
  assert.match(range(), /^1–25 of /);
  fkEl(m, `z:${PC}|pick`).click();
  const confirm = fkEl(m, "send|confirm");
  assert.match(confirm.textContent, /Send all 9999 items to Office PC/);
  confirm.click();
  await tick();
  assert.deepEqual(sent, paths.filter(p => !p.endsWith("/file-9900.txt")));
});

test("invalid or oversized native drops preserve the previous batch but never arm a send", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  await m.drops[0](["/tmp/keep.txt", "/tmp/keep.txt"]);
  const review = m.root.querySelector("[data-send-review]");
  assert.match(txt(review), /1 item selected/);
  assert.match(txt(review), /hidden files/);
  for (const pending of [
    ["/tmp/new", "relative"], ["/tmp/../other"], ["/"], [null], ["/" + "ü".repeat(2048)],
    Array(10001).fill("/too-many"),
  ]) {
    fkEl(m, `z:${PC}|pick`).click();
    await m.drops[0](pending);
    assert.match(txt(review), /keep.txt/);
    assert.match(m.root.querySelector("[data-drop-msg]").textContent, /previous selection/);
    fkEl(m, "send|confirm").click();
  }
  assert.ok(!m.ipc.calls().some(c => c.cmd === "files_send"));
});

test("an expired draft stays visible and cannot be sent until the files are reselected", async t => {
  let now = 0;
  const m = await open(undefined, {}, { now: () => now });
  t.after(() => m.panel.unmount());
  await m.drops[0](["/tmp/keep.txt"]);
  fkEl(m, `z:${PC}|pick`).click();
  const confirm = fkEl(m, "send|confirm");
  now = 600000;
  confirm.click();
  assert.match(m.root.querySelector("[data-drop-msg]").textContent, /expired.*10 minutes/);
  assert.match(txt(m.root.querySelector("[data-send-review]")), /keep.txt/);
  assert.equal(confirm.getAttribute("aria-disabled"), "true");
  assert.ok(!m.ipc.calls().some(c => c.cmd === "files_send"));
  await m.drops[0](["/tmp/keep.txt"]);
  fkEl(m, `z:${PC}|pick`).click();
  assert.equal(confirm.getAttribute("aria-disabled"), null);
});

test("a destination rejected by the engine requires a new review even before the next snapshot", async t => {
  let attempts = 0;
  const m = await open(undefined, { files_send: () => { attempts++; throw { code: "belum_tersedia", message: "Review the destination again." }; } });
  t.after(() => m.panel.unmount());
  await m.drops[0](["/tmp/report"]);
  fkEl(m, `z:${PC}|pick`).click();
  const send = fkEl(m, "send|confirm");
  send.click(); await tick();
  assert.match(txt(m.root.querySelector("[data-send-review]")), /report/);
  assert.equal(send.getAttribute("aria-disabled"), "true");
  send.click();
  assert.equal(attempts, 1);
});

test("clipboard actions follow the current session and cannot repeat a send in progress", async t => {
  const m = await open(s => { s.peers[0].session = "11"; s.clipboard.status = "idle"; });
  t.after(() => m.panel.unmount());
  const send = () => fkEl(m, `c|send|${PC}`);
  const sent = () => m.ipc.calls().filter(c => c.cmd === "clipboard_send").map(c => c.args);
  const old = send();
  m.s.peers[0].session = "18446744073709551615";
  m.panel.update(m.s);
  old.click();
  assert.deepEqual(sent(), []);
  send().click();
  await tick();
  assert.deepEqual(sent(), [{ peer: PC, session: "18446744073709551615" }]);
  m.panel.update({ ...m.s, clipboard: { ...m.s.clipboard, status: "sending", recipient: { device: PC } } });
  assert.equal(send().getAttribute("aria-disabled"), "true");
  send().click();
  assert.equal(sent().length, 1);
  m.panel.update(m.s);
  assert.equal(send().getAttribute("aria-disabled"), null);
});

test("system suspension blocks clipboard sends and resumes without changing the user's pause", async t => {
  const m = await open(s => { s.clipboard.status = "idle"; });
  t.after(() => m.panel.unmount());
  const pause = fkEl(m, "c|pause");
  m.panel.update({ ...m.s, session_blocked: true });
  assert.match(m.root.querySelector("[data-clip-status]").textContent, /system confirms.*active and unlocked.*stay local/);
  assert.equal(pause.getAttribute("aria-disabled"), "true");
  pause.click();
  fkEl(m, `c|send|${PC}`).click();
  assert.ok(!m.ipc.calls().some(c => c.cmd === "clipboard_pause" || c.cmd === "clipboard_send"));
  m.panel.update({ ...m.s, clipboard: { ...m.s.clipboard, paused: true } });
  assert.match(pause.textContent, /Resume/);
  assert.equal(pause.getAttribute("aria-disabled"), null);
  assert.equal(fkEl(m, `c|send|${PC}`).getAttribute("aria-disabled"), "true");
});

test("review canonical and case-only file name conflicts across pages before sending", async t => {
  let sent;
  const m = await open(undefined, { files_send: ({ paths }) => { sent = paths; } });
  t.after(() => m.panel.unmount());
  const files = Array.from({length: 35}, (_, i) => `/photos/image-${i}.jpg`);
  const decomposed = "/a/カ\u3099.JPG";
  await m.drops[0]([decomposed, ...files, "C:\\b\\ガ.jpg"]);
  fkEl(m, `z:${PC}|pick`).click();
  const send = fkEl(m, "send|confirm");
  assert.match(m.root.querySelector('[id="tr-name-conflicts"]').textContent, /2 items share/);
  assert.equal(send.getAttribute("aria-disabled"), "true");
  send.click();
  assert.equal(sent, undefined);
  fkEl(m, "send|conflicts").click();
  const names = () => m.root.querySelectorAll("[data-name-conflict]");
  assert.equal(names().length, 2);
  const filter = fkEl(m, "send|filter");
  filter.value = "ガ.jpg";
  filter.dispatch("input");
  assert.equal(names().length, 2);
  names()[1].querySelector("button").click();
  assert.equal(names().length, 0);
  assert.equal(send.getAttribute("aria-disabled"), null);
  send.click();
  assert.deepEqual(sent, [decomposed, ...files]);
});

test("preparing large files shows local checks and keeps Cancel stable until the offer is sent", async t => {
  const m = await open(withTransfer({type: "preparing"}, { done: 0, total: 0 }));
  t.after(() => m.panel.unmount());
  const card = () => m.root.querySelector(`[data-transfer="${OFFER}"]`);
  const prog = card().querySelector("progress");
  const cancel = one(card(), /^Cancel transfer$/);
  const line = card().querySelector("[data-progress]");
  const update = changes => {
    Object.assign(m.s.transfers[0], changes);
    m.panel.update(structuredClone(m.s));
  };
  assert.match(line.textContent, /Reading file list/);
  update({preparation: {entries: 23, checked: 0}});
  assert.equal(prog.hasAttribute("value"), false);
  assert.match(line.textContent, /23 items/);
  update({preparation: {entries: 24, checked: 1024, total: 4096}});
  assert.equal(card().querySelector("progress"), prog);
  assert.equal(one(card(), /^Cancel transfer$/), cancel);
  assert.match(line.textContent, /24 items.*Checking 1.0 KB of 4.0 KB \(25%\)/);
  assert.equal(prog.getAttribute("value"), "1024");
  assert.equal(card().querySelector("[data-estimate]").textContent, "");
  update({state: {type:"offered"}, total: 4096});
  assert.match(card().querySelector("[data-progress]").textContent, /0 B of 4.0 KB/);
  assert.doesNotMatch(txt(card()), /Checking|Reading file list/);
});

test("show files can retry after a timeout without a stale reply replacing the new result", async t => {
  const pending = [];
  const done = { type: "done", entries: [{ entry: "saved.txt", outcome: { type: "published" } }] };
  const m = await open(withTransfer(done, { direction: "receive", can_reveal: true }), {
    transfer_reveal: () => new Promise((resolve, reject) => pending.push({ resolve, reject })),
  });
  t.after(() => m.panel.unmount());
  t.mock.timers.enable({ apis: ["setTimeout"] });
  one(m.root, /^Show files$/).click();
  t.mock.timers.tick(8000);
  assert.match(txt(m.root), /file manager hasn’t responded/);
  one(m.root, /^Show files$/).click();
  pending[0].reject(new Error("Old file manager error"));
  await new Promise(setImmediate);
  assert.equal(one(m.root, /^Locating files/).getAttribute("aria-busy"), "true");
  pending[1].resolve();
  await new Promise(setImmediate);
  assert.doesNotMatch(txt(m.root), /Old file manager error|hasn’t responded/);
  assert.equal(one(m.root, /^Show files$/).hasAttribute("aria-busy"), false);
});

test("Sharing follows connection attempts and waits for a fresh choice without losing the files", async () => {
  const m = await open(s => {
    s.peers = [s.peers[0]];
    s.roster = [];
    s.clipboard = { paused: false, status: "idle" };
    Object.assign(s.peers[0], { session: "12", receive_label: "Original folder" });
  });
  const update = patch => {
    Object.assign(m.s.peers[0], patch);
    m.panel.update(m.s);
  };
  const zone = () => m.root.querySelector(`[data-zone="${PC}"]`);
  const clipboard = () => m.root.querySelector(`[data-clip-peer="${PC}"]`);
  const scope = () => m.root.querySelector("[data-clip-status]").textContent;
  const hint = () => m.root.querySelector("[data-drop-msg]").textContent;
  one(zone(), /^Select$/).click();
  await m.drops[0](["/tmp/keep.pdf"]);
  update({ online: false, connecting: true, session: undefined });
  for (const row of [zone(), clipboard()]) {
    assert.match(txt(row), /Connecting…/);
    assert.doesNotMatch(txt(row), /disconnected/i);
  }
  assert.match(scope(), /Connecting.*local/);
  assert.doesNotMatch(txt(zone()), /Original folder/);
  assert.ok(one(zone(), /^Select$/).hasAttribute("disabled"));
  assert.equal(one(clipboard(), /^Send clipboard to/).getAttribute("aria-disabled"), "true");
  update({ connecting: false });
  assert.match(txt(clipboard()), /disconnected/i);
  assert.match(scope(), /No paired computer is connected/);
  update({ connecting: true });
  assert.match(txt(clipboard()), /Connecting…/);
  update({ online: true, connecting: false, session: "13", receive_label: "New folder" });
  assert.match(hint(), /select .*again/i);
  assert.doesNotMatch(hint(), /another computer/);
  assert.match(txt(zone()), /New folder/);
  assert.match(txt(m.root.querySelector("[data-send-review]")), /keep.pdf/);
  assert.equal(fkEl(m, "send|confirm").getAttribute("aria-disabled"), "true");
  fkEl(m, "send|confirm").click();
  assert.ok(!m.ipc.calls().some(c => ["clipboard_send", "files_send"].includes(c.cmd)));
  one(zone(), /^Select$/).click();
  one(m.root, /^Send files to Office PC$/).click();
  await tick();
  const sends = m.ipc.calls().filter(c => c.cmd === "files_send");
  assert.equal(sends.length, 1);
  assert.deepEqual(sends[0].args.review, { session: "13", receive_label: "New folder" });
  m.panel.unmount();
});

test("clipboard recovery stops observing a pending read when Sharing unmounts", async t => {
  let finish, refreshes = 0;
  const m = await open(undefined, { clipboard_pause: () => new Promise(() => {}) }, {
    state: { refresh: () => new Promise((_, reject) => { finish = reject; }) },
    refreshClipboard: () => { refreshes++; },
  });
  t.mock.timers.enable({ apis: ["setTimeout"] });
  fkEl(m, "c|pause").click();
  t.mock.timers.tick(5000);
  assert.equal(refreshes, 2);
  m.panel.unmount();
  finish(Error("closed"));
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(refreshes, 2);
  assert.deepEqual(m.notes, []);
  assert.equal(m.root.children.length, 0);
});

async function pendingSend(t) {
  const requests = [], reads = [];
  const m = await open(undefined, {
    files_send: args => new Promise((resolve, reject) => requests.push({ args, resolve, reject })),
  }, { state: { refresh: () => new Promise((resolve, reject) => reads.push({ resolve, reject })) } });
  t.after(() => m.panel.unmount());
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const start = async (path = "/private/tax.csv") => {
    await m.drops[0]([path]);
    fkEl(m, `z:${PC}|pick`).click();
    fkEl(m, "send|confirm").click();
  };
  const advance = async ms => { t.mock.timers.tick(ms); await new Promise(resolve => setImmediate(resolve)); };
  await start();
  return { m, requests, reads, start, advance,
    check: () => fkEl(m, "send|check"), clear: () => fkEl(m, "send|clear"),
    live: () => m.root.querySelector("[data-drop-msg]").textContent };
}

test("delayed file offer permits reviewing Transfers without replaying or guessing a match", async t => {
  await withFocus(async () => {
    const { m, requests, reads, advance, check, clear, live } = await pendingSend(t);
    const send = fkEl(m, "send|confirm");
    send.focus();
    await advance(4900);
    assert.equal(reads.length, 0);
    assert.equal(requests.length, 1);
    await advance(200);
    assert.match(live(), /not confirmed|no confirmation/i);
    assert.match(live(), /under In progress/);
    assert.equal(m.root.querySelector('[data-transfers="active"]').hidden, false);
    assert.doesNotMatch(live(), /private|tax.csv/i);
    assert.ok(!check().hidden && !clear().hasAttribute("aria-disabled"));
    assert.match(m.panel.restartBlock(), /transfer/i);
    assert.equal(m.doc.activeElement, send);
    check().click();
    check().click();
    assert.equal(reads.length, 1);
    assert.equal(m.doc.activeElement.getAttribute("id"), "tr-active-title");
    const newer = structuredClone(m.s);
    newer.transfers = [{ ...m.s.transfers[0], offer: "cc".repeat(16), direction: "send", peer: PC, state: { type: "preparing" } }];
    m.panel.update(newer);
    reads[0].resolve();
    await advance(100);
    assert.match(live(), /not confirmed|no confirmation/i);
    send.click();
    await m.drops[0](["/tmp/intruder.txt"]);
    await advance(15000);
    assert.equal(requests.length, 1);
    assert.equal(send.getAttribute("aria-disabled"), "true");
    assert.equal(send.getAttribute("aria-busy"), "true");
    assert.match(live(), /under In progress/);
    assert.equal(reads.length, 1);
    requests[0].resolve({ offer: OFFER });
    await advance(100);
    assert.match(live(), /Requested transfer/);
    assert.ok(check().hidden && clear().closest("[hidden]"));
    assert.equal(m.panel.restartBlock(), null);
    assert.equal(m.doc.activeElement.getAttribute("id"), "tr-active-title");
    // Nothing is running any more: focus never stays in a hidden section.
    m.panel.update({ ...newer, transfers: [] });
    assert.equal(m.doc.activeElement.getAttribute("id"), "tr-zona-judul");
    assert.equal(requests.length, 1);
  });
});

for (const outcome of ["accept", "reject"]) {
  test("delayed file offer can be cleared locally and cannot replace a new selection on late " + outcome, async t => {
    await withFocus(async () => {
      const { m, requests, reads, advance, start, clear, check, live } = await pendingSend(t);
      await advance(5100);
      assert.ok(clear() && !clear().hidden);
      assert.match(live(), /won.t cancel|does not cancel/i);
      const old = clear();
      old.focus();
      old.click();
      assert.equal(m.doc.activeElement, fkEl(m, "send|pick"));
      assert.ok(m.root.querySelector("[data-send-review]").hidden);
      assert.match(live(), /selection cleared/i);
      assert.match(live(), /transfer/i);
      assert.equal(m.panel.restartBlock(), null);
      assert.equal(m.ipc.calls().filter(c => /transfer_cancel|transfer_answer/.test(c.cmd)).length, 0);
      assert.equal(requests.length, 1);
      assert.equal(reads.length, 0);
      await start("/different/notes.txt");
      assert.equal(requests.length, 2);
      old.click();
      check().click();
      assert.deepEqual(requests[1].args.paths, ["/different/notes.txt"]);
      if (outcome === "accept") requests[0].resolve({ offer: OFFER });
      else requests[0].reject(new Error("old send failed"));
      await advance(100);
      assert.equal(fkEl(m, "send|confirm").getAttribute("aria-busy"), "true");
      assert.ok(!m.root.querySelector("[data-send-review]").hidden);
      assert.doesNotMatch(live(), /old send|requested transfer/i);
      requests[1].resolve({ offer: RECV });
      await advance(5000);
      assert.equal(m.panel.restartBlock(), null);
      assert.ok(clear().closest("[hidden]"));
      assert.equal(requests.length, 2);
    });
  });
}

test("delayed file offer keeps the reviewed destination and supports a failed status read", async t => {
  const { m, requests, reads, advance, check, clear, live } = await pendingSend(t);
  const title = m.root.querySelector('[id="tr-tinjau-judul"]');
  const before = title.textContent;
  const changed = structuredClone(m.s);
  changed.peers = [];
  m.panel.update(changed);
  assert.equal(title.textContent, before);
  await advance(5100);
  check().click();
  reads[0].reject(new Error("private state detail"));
  await advance(50);
  assert.doesNotMatch(live(), /private state detail/);
  assert.match(live(), /could not refresh/i);
  assert.ok(!clear().hidden);
  check().click();
  assert.equal(reads.length, 2);
  requests[0].reject(new Error("Computer offline"));
  await advance(50);
  reads[1].resolve();
  await advance(50);
  assert.match(live(), /could not send.*computer offline/i);
  assert.ok(!m.root.querySelector("[data-send-review]").hidden);
  assert.ok(check().hidden && !clear().hasAttribute("aria-disabled"));
  assert.equal(requests.length, 1);
});

test("delayed file offer ignores stale status checks after unmount and never starts another send", async t => {
  const { m, requests, reads, advance, check } = await pendingSend(t);
  await advance(5100);
  assert.ok(check() && !check().hidden);
  const old = check();
  old.click();
  m.panel.unmount();
  old.click();
  reads[0].reject(new Error("late refresh"));
  requests[0].resolve({ offer: OFFER });
  await advance(12000);
  assert.equal(m.root.children.length, 0);
  assert.equal(reads.length, 1);
  assert.equal(requests.length, 1);
});
