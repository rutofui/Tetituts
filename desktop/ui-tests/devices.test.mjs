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
// Requests start in Connect a computer. Devices shows the code and the outcome.
async function withConnect(m, state = base()) {
  const root = m.doc.createElement("section");
  const panel = (await import(pathToFileURL(path.join(UI_DIR, "panels", "connect.js")).href)).mount(root, m.ctx);
  panel.update(structuredClone(state));
  const pair = name => root.querySelector(`[data-candidate="${name}"]`).querySelector('[data-action="pair"]');
  return { root, panel, pair, text: role => root.querySelector(`[data-role="${role}"]`).textContent };
}
const prompt = (o = {}) => ({ type: "pairing_prompt", attempt: 3, name: "Office PC", code: "482913", fingerprint: "ab12cd34ef567890".repeat(4), initiator: false, ...o });
// Step 1 compares the code. The access choices follow once it matches.
const matched = m => q(m, '[data-action="pair-match"]')?.click();
const asked = (m, ev) => { m.ipc["emit"](PAIRING, ev); matched(m); };
// Approve what is selected, or pair without access when nothing is.
const approve = m => {
  const accept = q(m, '[data-action="pair-accept"]');
  (accept.getAttribute("aria-disabled") === "true" ? q(m, '[data-action="pair-none"]') : accept).click();
};
const flags = (m, attr) => Object.fromEntries(qa(m, `[${attr}]`).map((e) => [e.getAttribute(attr), e.checked]));

test("Devices distinguishes direct, relayed, unknown and offline routes and updates latency", async () => {
  const s = localState();
  const m = await open(s);
  const p = s.peers.find(peer => peer.id === P3);
  const label = () => q(m, `[data-peer="${P3}"] [data-field="route"]`)?.textContent;
  assert.match(label(), /Direct on local network/);
  for (const [route, expected] of [
    [{kind: "tailscale", class: "slow", direct: false, rtt_ms: 130}, /Relayed via Tailscale · slow route · round trip ≤ 130 ms/],
    [{kind: "tailscale", class: "slow"}, /^Tailscale$/],
    [{kind: "tailscale", class: "slow", direct: true}, /^Direct via Tailscale$/],
    [{kind: "tailscale", class: "slow", direct: true, rtt_ms: 10}, /^Direct via Tailscale · round trip ≤ 10 ms$/],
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

test("Devices distinguishes the active connection from ready backup routes", async t => {
  const s = localState(), p = s.peers[0];
  p.route = {kind: "lan", class: "fast"};
  p.standby_routes = ["ble", "tailscale"];
  const m = await open(s);
  t.after(() => m.panel.unmount());
  const standby = () => q(m, `[data-peer="${p.id}"] [data-field="standby"]`)?.textContent;
  assert.equal(standby(), "On standby · Tailscale · Bluetooth");
  p.route = {kind: "ble", class: "slow"};
  p.standby_routes = ["lan"];
  m.panel.update(structuredClone(s));
  assert.equal(standby(), "On standby · LAN");
  p.online = false;
  m.panel.update(structuredClone(s));
  assert.equal(standby(), undefined);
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

test("Tailscale lease timing alone cannot trigger a lag warning", async () => {
  const { slowRouteNotice } = await import(pathToFileURL(path.join(UI_DIR, "panels/devices/route.js")).href);
  const messages = [];
  const check = slowRouteNotice(message => messages.push(message));
  const peer = direct => ({ online: true, id: P3, route: { kind: "tailscale", direct, class: "slow" } });
  const see = direct => check([peer(direct)], () => "Office PC");
  for (const direct of [undefined, true, undefined]) see(direct);
  assert.equal(messages.length, 0);
  see(false);
  assert.equal(messages.length, 1);
  see(true);
  see(false);
  assert.equal(messages.length, 1);
});

test("slow route notice waits for idle, survives snapshots and cools down across reconnects", async () => {
  const { slowRouteNotice } = await import(pathToFileURL(path.join(UI_DIR, "panels/devices/route.js")).href);
  const messages = [], targets = [];
  let now = 0, busy = true;
  const notice = slowRouteNotice((message, opts) => {
    assert.equal(opts.ifIdle, true);
    assert.equal(opts.panel, "devices");
    assert.ok(opts.connection);
    if (busy) return 0;
    targets.push(opts.device);
    return messages.push(message);
  }, () => now);
  const check = peers => notice(peers, id => `Desk · ID ${id.slice(0, 8)}`);
  const peer = { online: true, id: P3, name: "Desk", addresses: ["private"], route: {class: "slow"} };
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
  assert.ok(messages[0].startsWith(`Desk · ID ${P3.slice(0, 8)} `), "Duplicate names keep their ID");
  assert.doesNotMatch(messages[0], /private/);
  check([]);
  check([peer]);
  assert.equal(messages.length, 2);
  // The computer that became slow is named, not one that already was.
  now += 600001;
  check([peer, { ...peer, id: P2 }]);
  assert.deepEqual(targets, [P3, P3, P2]);
});

test("peer fixture dirender", async () => {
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
  const s = base(); s.peers = [];
  m.panel.update(s);
  assert.match(q(m, '[class="ui-empty"]').textContent, /No computers yet/);
  for (let i = 0; i < 3; i++) m.panel.update(base());
  assert.equal(qa(m, "[data-peer]").length, 2);
  assert.equal(qa(m, '[data-action="add-device"]').length, 1);
  m.panel.unmount();
});

test("without a saved computer, Devices leads to the one place that connects computers", async () => {
  const shown = [];
  const s = base(); s.peers = []; s.pairing = {}; s.me.controller = false;
  const m = await open(s, { show: (...args) => shown.push(args) });
  assert.ok(q(m, '[data-hint="controller"]').closest("[hidden]"));
  const add = q(m, '[data-action="add-device"]');
  add.click();
  s.pairing = { open_until: Date.now() + 60000 };
  m.panel.update(structuredClone(s));
  add.click();
  assert.deepEqual(shown, [["connect", { start: true }], ["connect", {}]]);
  m.panel.update(null);
  assert.ok(add.hidden);
  m.panel.unmount();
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
  assert.equal(q(m, '[data-field="fingerprint"]').textContent, prompt().fingerprint);
  assert.ok(q(m, "summary"));
  assert.ok(!q(m, '[data-action="pair-accept"]'), "the code step offers no access");
  matched(m);
  assert.equal(cmds(m, "pairing_confirm").length, 0, "a matching code decides nothing on its own");
  assert.equal(q(m, '[data-field="code"]').textContent, "482913");
  q(m, '[data-preset="control"]').click();
  approve(m);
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
  assert.equal(q(m, '[data-device-status]').textContent, "Pairing succeeded");
});

test("one held key or double-click never runs through both pairing steps", () => withDom(async focused => {
  const m = await open(localState());
  m.ipc.emit(PAIRING, prompt({ initiator: true, supports_requests: true }));
  assert.ok(focused.at(-1) === q(m, '[data-step="code"]'));
  matched(m);
  assert.ok(focused.at(-1) === q(m, '[data-step="access"]'), "a repeated Enter must land on the dialog, not on a button");
  assert.equal(q(m, '[data-field="step"]').textContent, "Step 2 of 2");
  // The second click of a double-click carries its click count.
  for (const action of ["pair-none", "pair-reject"]) q(m, `[data-action="${action}"]`).dispatch("click", { detail: 2 });
  assert.equal(cmds(m, "pairing_confirm").length, 0);
  q(m, '[data-action="pair-none"]').click();
  const { accept, perms, request } = cmds(m, "pairing_confirm")[0].args;
  assert.ok(accept && ![...Object.values(perms), ...Object.values(request)].some(Boolean));
  m.panel.unmount();
}));

test("a request that arrives while the code is compared waits for the second step", () => withDom(async focused => {
  const m = await open({ ...localState(), peers: [] });
  m.ipc.emit(PAIRING, prompt({ supports_requests: true }));
  const match = q(m, '[data-action="pair-match"]');
  m.doc.activeElement = match;
  const before = focused.length;
  m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { control: true } });
  assert.ok(q(m, '[data-action="pair-match"]') === match && focused.length === before, "the review moved the focus");
  match.click();
  assert.equal(q(m, '[id="dev-dlg-title"]').textContent, "Review access for Office PC");
  assert.ok(q(m, '[data-preset="control"]') && !q(m, '[data-preset="files"]'));
  m.panel.unmount();
}));

test("a finished request cannot reopen a prompt or overwrite a later decision", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  const result = (attempt, ok) => m.ipc.emit(PAIRING, { type: "pairing_result", attempt, ok, why: ok ? null : "rejected" });
  result(1, false);
  m.ipc.emit(PAIRING, prompt({ attempt: 1 }));
  assert.ok(!q(m, '[role="dialog"]'));
  m.ipc.emit(PAIRING, prompt({ attempt: 2 }));
  result(2, true);
  result(1, false);
  assert.equal(q(m, "[data-device-status]").textContent, "Pairing succeeded");
  assert.equal(cmds(m, "pairing_confirm").length, 0);
});

test("a replaced code stays retired after the new dialog closes", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  const old = { type: "pairing_result", attempt: 1, ok: false, why: "rejected" };
  m.ipc.emit(PAIRING, prompt({ attempt: 1 }));
  m.ipc.emit(PAIRING, prompt({ attempt: 2, code: "654321" }));
  m.ipc.emit(PAIRING, old);
  assert.equal(q(m, '[data-field="code"]').textContent, "654321");
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 2, ok: true });
  m.ipc.emit(PAIRING, old);
  m.ipc.emit(PAIRING, prompt({ attempt: 1 }));
  assert.equal(q(m, "[data-device-status]").textContent, "Pairing succeeded");
  assert.ok(!q(m, '[role="dialog"]'));
  assert.deepEqual(cmds(m, "pairing_confirm").map(c => [c.args.attempt, c.args.accept]), [[1, false]]);
});

test("device status cannot be overwritten by malformed results or retired attempts after remount", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  const old = { type: "pairing_result", attempt: 1, ok: false, why: "connection_timeout" };
  m.ipc.emit(PAIRING, old);
  await remount(m, base(), NOOPS);
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 2, ok: true });
  m.ipc.emit(PAIRING, old);
  assert.equal(q(m, "[data-device-status]").textContent, "Pairing succeeded");
  for (const attempt of [null, undefined, 0, -1, 1.5, "3", 2 ** 53]) {
    m.ipc.emit(PAIRING, { ...old, attempt });
    m.ipc.emit(PAIRING, prompt({ attempt }));
    assert.ok(!q(m, '[role="dialog"]'));
    assert.equal(q(m, "[data-device-status]").textContent, "Pairing succeeded");
  }
  m.ipc.emit(PAIRING, { ...old, attempt: 3, ok: "false" });
  assert.equal(q(m, "[data-device-status]").textContent, "Pairing succeeded");
  m.ipc.emit(PAIRING, prompt({ attempt: 3 }));
  assert.ok(q(m, '[role="dialog"]'));
});

test("a new request replaces the previous timeout immediately and waits for its own command ID", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  let reply;
  await remount(m, base(), { pair_with: () => new Promise(resolve => { reply = resolve; }) });
  const c = await withConnect(m);
  const status = () => q(m, "[data-device-status]").textContent;
  const emit = event => m.ipc.emit(PAIRING, { type: "pairing_result", ...event });
  c.pair("Linux Laptop").click();
  await tick();
  reply({ attempt: 1 });
  await tick();
  emit({ attempt: 1, ok: false, why: "connection_timeout" });
  assert.match(status(), /timed out/);
  c.pair("Linux Laptop").click();
  await tick();
  assert.equal(status(), "", "the old outcome does not stay beside the new request");
  assert.match(c.text("status"), /Sending pairing request/);
  emit({ attempt: 5, ok: true });
  emit({ attempt: 2, ok: false, why: "rejected" });
  emit({ attempt: 2, ok: true });
  assert.match(c.text("status"), /Sending pairing request/);
  reply({ attempt: 2 });
  await tick();
  assert.equal(c.text("error"), "Pairing was declined.");
  assert.ok(!c.pair("Linux Laptop").hasAttribute("aria-disabled"));
});

for (const accepted of [true, false]) {
  test("a late pairing command reply preserves the user's " + (accepted ? "approval" : "decline"), async t => {
    const m = await open();
    t.after(() => m.panel.unmount());
    let ack;
    await remount(m, base(), {
      ...NOOPS,
      pair_with: () => new Promise(resolve => { ack = resolve; }),
    });
    const c = await withConnect(m);
    c.pair("Linux Laptop").click();
    await tick();
    asked(m, prompt({ attempt: 45, initiator: true }));
    if (accepted) approve(m);
    else q(m, '[data-action="pair-reject"]').click();
    await tick();
    const status = () => q(m, "[data-device-status]").textContent;
    const decision = status();
    assert.match(decision, accepted ? /Waiting for the other computer/ : /declined/);
    ack({ attempt: 45 });
    await tick();
    assert.equal(status(), decision);
    assert.deepEqual(cmds(m, "pairing_confirm").map(c => c.args.accept), [accepted]);
    m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 45, ok: accepted, why: accepted ? null : "rejected" });
    assert.ok(!c.pair("Linux Laptop").hasAttribute("aria-disabled"));
    assert.match(status(), accepted ? /succeeded/ : /declined/);
  });
}

for (const [accept, why] of [[true, null], [true, "rejected"], [true, "gagal_simpan"], [true, "expired"], [false, "rejected"]]) {
  for (const reply of ["reject", "invalid", "missing"]) {
    test(`terminal prompt survives a late start reply ${reply} ${accept} ${why}`, async t => {
      const m = await open();
      t.after(() => m.panel.unmount());
      let finish;
      await remount(m, base(), {
        ...NOOPS,
        pair_with: () => new Promise((resolve, reject) => {
          finish = () => reply === "reject" ? reject(new Error("late transport error"))
            : resolve(reply === "invalid" ? { attempt: -1 } : {});
        }),
      });
      const button = (await withConnect(m)).pair("Linux Laptop");
      button.click();
      await tick();
      asked(m, prompt({ attempt: 48, initiator: true }));
      if (accept) approve(m);
      else q(m, '[data-action="pair-reject"]').click();
      await tick();
      m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 48, ok: !why, why });
      const status = () => q(m, "[data-device-status]").textContent;
      const outcome = status();
      assert.match(outcome, ({ rejected: /declined/, gagal_simpan: /save the pairing/, expired: /expired/ })[why] ?? /succeeded/);
      finish();
      await tick();
      assert.equal(status(), outcome);
      assert.ok(!button.hasAttribute("aria-disabled"));
      assert.deepEqual(cmds(m, "pairing_confirm").map(c => c.args.accept), [accept]);
      assert.equal(cmds(m, "pair_with").length, 1);
    });
  }
}

test("a prompt result releases its start request while the original reply is still missing", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  let release, id = 61;
  await remount(m, base(), {
    ...NOOPS,
    pair_with: () => id === 61 ? new Promise((_, reject) => { release = reject; }) : { attempt: id },
  });
  const c = await withConnect(m);
  const button = c.pair("Linux Laptop");
  button.click();
  await tick();
  m.ipc.emit(PAIRING, prompt({ attempt: id, initiator: true }));
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: id, ok: false, why: "expired" });
  assert.ok(!button.hasAttribute("aria-disabled"));
  id++;
  button.click();
  await tick();
  release(new Error("late start"));
  await tick();
  assert.ok(button.hasAttribute("aria-disabled"));
  assert.match(c.text("status"), /Pairing request sent/);
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: id, ok: true });
  assert.equal(q(m, "[data-device-status]").textContent, "Pairing succeeded");
  assert.ok(!button.hasAttribute("aria-disabled"));
});

test("malformed pairing command IDs never block the next explicit retry", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  let id;
  await remount(m, base(), { pair_with: () => ({ attempt: id }) });
  const c = await withConnect(m);
  const button = c.pair("Linux Laptop");
  for (id of [0, -1, 0.5, "3", 2 ** 53, null]) {
    button.click();
    await tick();
    assert.ok(!button.hasAttribute("aria-disabled"));
    assert.match(c.text("error"), /try again/i);
  }
  id = 46;
  button.click();
  await tick();
  assert.ok(button.hasAttribute("aria-disabled"));
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: id, ok: true });
  assert.equal(q(m, "[data-device-status]").textContent, "Pairing succeeded");
  assert.equal(cmds(m, "pair_with").length, 7);
});

test("a delayed result for a superseded code does not replace a newer prompt", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  m.ipc.emit(PAIRING, prompt({ attempt: 1 }));
  q(m, '[data-action="pair-reject"]').click();
  await tick();
  m.ipc.emit(PAIRING, prompt({ attempt: 2, code: "654321" }));
  m.ipc.emit(PAIRING, prompt({ attempt: 1 }));
  assert.equal(q(m, '[data-field="code"]').textContent, "654321");
  assert.deepEqual(cmds(m, "pairing_confirm").map(c => c.args.attempt), [1]);
});

test("pairing outcomes give a next step without exposing internal errors", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  let attempt = 3;
  for (const [why, txt] of [["rejected", /^Pairing was declined\.$/], ["failed", /Pairing did not finish.*Check.*connection/],
    ["connection_timeout", /timed out before a code appeared.*Connect a computer/],
    ["target_window_closed", /isn’t accepting requests.*Connect a computer/]]) {
    m.ipc.emit(PAIRING, prompt({ attempt }));
    m.ipc.emit(PAIRING, { type: "pairing_result", attempt, ok: false, peer: null, why });
    assert.match(q(m, '[data-device-status]').textContent, txt);
    attempt++;
  }
  m.ipc.emit(PAIRING, prompt({ attempt }));
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt, ok: false, peer: null, why: "expired" });
  assert.match(q(m, '[data-device-status]').textContent, /pairing code expired.*Connect a computer.*new code/);
});

test("unknown pairing results use a safe message in the panel and the notification", async t => {
  const notices = [];
  const m = await open(base(), { notify: text => notices.push(text) });
  t.after(() => m.panel.unmount());
  m.root.hidden = true;
  let attempt = 3;
  for (const why of ["unexpected_internal_detail", "constructor", "__proto__", "toString", null, {}, ["rejected"]]) {
    m.ipc.emit(PAIRING, { type: "pairing_result", attempt: attempt++, ok: false, peer: null, why });
    const label = q(m, '[data-device-status]').textContent;
    assert.match(label, /^Pairing did not finish.*Check.*connection/);
    assert.equal(notices.at(-1), label);
    assert.doesNotMatch(label, /internal_detail|object Object|constructor|rejected|function|__proto__/i);
  }
});

test("Tidak cocok: accept false, semua false; prompt baru menggantikan dan menolak attempt lama (n-N5)", async () => {
  const m = await open();
  const none = { control: false, broadcast: false, clip_read: false, clip_write: false, files_send: false, files_receive: false };
  asked(m, prompt({ attempt: 1, code: "111111" }));
  asked(m, prompt({ attempt: 2, code: "222222", initiator: true }));
  assert.equal(qa(m, '[role="dialog"]').length, 1);
  assert.equal(q(m, '[data-field="code"]').textContent, "222222");
  assert.ok(!q(m, "[data-dperm]"), "a new code starts again at the comparison");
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
  asked(m, prompt({ attempt: 1 }));
  asked(m, prompt({ attempt: 1 }));
  await tick();
  assert.equal(cmds(m, "pairing_confirm").length, 0);
  approve(m);
  asked(m, prompt({ attempt: 2 }));
  await tick();
  assert.deepEqual(cmds(m, "pairing_confirm").map((c) => [c.args.attempt, c.args.accept]), [[1, true]]);
});

test("bawaan sakelar penjawab dan pemrakarsa; perubahan ikut terkirim", async () => {
  const m = await open();
  asked(m, prompt());
  assert.deepEqual(flags(m, "data-dperm"), { control: false, broadcast: false, clip_read: false, clip_write: false, files_send: false, files_receive: false });
  assert.ok(q(m, '[data-dperm="make_controller"]') === null, "penjawab tanpa make_controller");
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: false, why: "rejected" });
  asked(m, prompt({ attempt: 4, initiator: true }));
  assert.deepEqual(flags(m, "data-dperm"), { control: false, broadcast: false, clip_read: false, clip_write: false, files_send: false, files_receive: false, make_controller: false });
  const s = base(); s.me.controller = false;
  m.panel.update(s);
  asked(m, prompt({ attempt: 4, initiator: true }));
  assert.equal(flags(m, "data-dperm").make_controller, false);
  q(m, '[data-preset="control"]').click();
  assert.equal(flags(m, "data-dperm").make_controller, true);
  const f = q(m, '[data-dperm="clip_read"]'); f.checked = true; f.dispatch("change");
  m.panel.update(s); // update tidak mengubah dialog
  approve(m);
  await tick();
  const a = cmds(m, "pairing_confirm")[0].args;
  assert.equal(a.make_controller, true);
  assert.equal(a.perms.clip_read, true);
  assert.equal(a.perms.control, false);
});

test("make_controller false bila me.controller true", async () => {
  const m = await open();
  asked(m, prompt({ initiator: true }));
  approve(m);
  await tick();
  assert.equal(cmds(m, "pairing_confirm")[0].args.make_controller, false);
});

test("Devices notices when the open pairing window ends without a new snapshot", async () => {
  mock.timers.enable({ apis: ["Date", "setTimeout"], now: 1795949950000 });
  try {
    const m = await open();
    const add = q(m, '[data-action="add-device"]');
    assert.match(add.textContent, /Accepting requests/);
    assert.ok(!add.hidden);
    m.doc.activeElement = add;
    let moves = 0;
    q(m, '[id="dev-h-peers"]').focus = () => { moves++; };
    mock.timers.tick(55000);
    // The tab above already offers Connect a computer. Do not repeat it here.
    assert.ok(add.hidden);
    assert.equal(moves, 1);
    assert.equal(cmds(m, "pairing_open").length + cmds(m, "pairing_close").length, 0);
    m.panel.unmount();
  } finally { mock.timers.reset(); }
});

test("aksi peer memakai argumen K-5", async () => {
  const s = controlReadyState();
  s.peers[0].their_perms = { ...s.peers[0].their_perms, control: true }; // Kendalikan hanya aktif bila diizinkan
  const m = await open(s);
  const click = async (a) => { q(m, `[data-peer="${P3}"] [data-action="${a}"]`).click(); await tick(); };
  q(m, `[data-peer="${P2}"] [data-action="connect"]`).click();
  await click("disconnect"); await click("focus");
  assert.deepEqual(cmds(m, "peer_connect")[0].args, { peer: P2 });
  assert.deepEqual(cmds(m, "peer_disconnect")[0].args, { peer: P3 });
  assert.deepEqual(cmds(m, "focus_set")[0].args, { target: { type: "peer", peer: P3 } });
  assert.ok(!q(m, '[data-action="focus-local"]'));
  // izin: ubah satu, enam bool
  const cb = q(m, `[data-peer="${P3}"] [data-perm="control"]`);
  cb.checked = false; cb.dispatch("change"); await tick();
  const before = { control: true, broadcast: true, clip_read: true, clip_write: true, files_send: true, files_receive: true };
  assert.deepEqual(cmds(m, "peer_set_perms")[0].args, { peer: P3, before, perms: { ...before, control: false } });
  const sw = q(m, `[data-peer="${P3}"] [data-option="swap_ctrl_cmd"]`);
  sw.checked = false; sw.dispatch("change"); await tick();
  assert.deepEqual(cmds(m, "peer_set_options")[0].args, {
    peer: P3, auto_connect: true, swap_ctrl_cmd: false, before: { auto_connect: true, swap_ctrl_cmd: true },
  });
  assert.equal(q(m, `[data-peer="${P3}"] [data-their="clip_read"]`).textContent, "Allowed");
  // lupakan: dua langkah
  await click("forget");
  assert.equal(cmds(m, "peer_forget").length, 0);
  q(m, '[data-action="forget-cancel"]').click();
  assert.equal(cmds(m, "peer_forget").length, 0);
  await click("forget");
  q(m, '[data-action="forget-confirm"]').click(); await tick();
  assert.deepEqual(cmds(m, "peer_forget")[0].args, { peer: P3 });
});

test("Shortcut help names the keys on both computers and stays specific to the selected peer", async () => {
  for (const [session, target, localKey, remoteKey] of [
    ["windows", "macos", "Win", "Cmd"], ["macos", "windows", "Cmd", "Win"],
    ["x11", "windows", "Super", "Win"], ["wayland", "macos", "Super", "Cmd"],
    ["x11", "linux", "Super", "Super"],
  ]) {
    const s = localState();
    s.backends = { session };
    const p = s.peers.find(peer => peer.id === P3);
    p.os = target;
    p.options.swap_ctrl_cmd = true;
    const m = await open(s, { os: "macos" });
    const row = () => q(m, `[data-peer="${P3}"]`);
    const input = () => row().querySelector('[data-option="swap_ctrl_cmd"]');
    const hint = () => row().querySelector('[data-field="keyboard-mapping"]');
    assert.equal(input().parent.querySelector("span").textContent, `Swap Ctrl and ${localKey}`);
    assert.equal(input().getAttribute("aria-describedby"), hint().getAttribute("id"));
    assert.match(hint().textContent, new RegExp(`Ctrl sends ${remoteKey} and ${localKey} sends Ctrl`));
    assert.match(hint().textContent, /keyboard layout/i);
    const other = q(m, `[data-peer="${P2}"] [data-field="keyboard-mapping"]`);
    const original = other.textContent;
    assert.notEqual(other.getAttribute("id"), hint().getAttribute("id"));
    input().checked = false;
    input().dispatch("change");
    assert.doesNotMatch(hint().textContent, /sends Ctrl/);
    assert.ok(hint().textContent.includes(remoteKey));
    assert.equal(other.textContent, original);
    await tick();
    m.panel.unmount();
  }
});

test("Pairing waits for the matching result before admitting another candidate", async () => {
  const s = base();
  s.settings.experimental.ble = true;
  const m = await open(s);
  let attempt = 0;
  await remount(m, s, { pair_with: () => ({ attempt: ++attempt }) });
  const c = await withConnect(m, s);
  c.pair("Linux Laptop").click();
  c.pair("Phone").click();
  await tick();
  assert.equal(cmds(m, "pair_with").length, 1);
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 99, ok: false, why: "closed" });
  assert.match(c.text("status"), /Pairing request sent/);
  assert.equal(c.pair("Phone").getAttribute("aria-disabled"), "true");
  c.pair("Phone").click();
  await tick();
  assert.equal(cmds(m, "pair_with").length, 1);
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 1, ok: false, why: "closed" });
  assert.ok(!c.pair("Phone").hasAttribute("aria-disabled"));
  c.pair("Phone").click();
  await tick();
  assert.deepEqual(cmds(m, "pair_with").map((x) => x.args), [
    { endpoint: { type: "ip", value: "192.168.1.31:24832" } },
    { endpoint: { type: "ble", value: "AA:BB:CC:DD:EE:FF" } },
  ]);
});

test("bukan pengendali: petunjuk tampil dan reject bukan_pengendali", async () => {
  const s = base(); s.me.controller = false;
  const m = await open(s);
  assert.match(q(m, '[data-hint="controller"]').textContent, /Control other computers/);
  assert.ok(q(m, `[data-peer="${P2}"] [data-action="connect"]`));
  const m2 = await open();
  assert.equal(q(m2, '[data-hint="controller"]').textContent, "");
  await remount(m2, base(), { peer_connect: () => { throw { code: "bukan_pengendali", message: "x" }; } });
  q(m2, `[data-peer="${P2}"] [data-action="connect"]`).click();
  await tick();
  assert.match(q(m2, '[data-device-status]').textContent, /Control other computers/);
  await remount(m2, base(), { peer_connect: () => { throw { code: "lain", message: "Gagal total" }; } });
  q(m2, `[data-peer="${P2}"] [data-action="connect"]`).click();
  await tick();
  assert.equal(q(m2, '[data-device-status]').textContent, "Gagal total");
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
  const st = q(m, '[data-device-status]');
  assert.equal(st.getAttribute("aria-live"), "polite");
  assert.ok(qa(m, "input").length > 0);
  const src = fs.readFileSync(path.join(UI_DIR, "panels", "devices.js"), "utf8");
  assert.ok(!src.includes("__TAURI__"));
});

test("fingerprint penuh ada di <details>; penjelasan pengendali hanya di pemrakarsa", async () => {
  const m = await open();
  m.ipc.emit(PAIRING, prompt({ initiator: true }));
  const det = q(m, '[data-field="fingerprint_box"]');
  assert.equal(det.querySelector('[data-field="fingerprint"]').textContent, prompt().fingerprint);
  assert.ok(det.querySelector("summary"));
  matched(m);
  assert.match(q(m, '[data-field="controller_note"]').textContent, /can read the data it forwards/);
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: false, why: "rejected" });
  asked(m, prompt({ attempt: 4 }));
  assert.ok(q(m, '[data-field="customize"]'));
  assert.ok(q(m, '[data-field="controller_note"]') === null, "penjawab tanpa penjelasan pengendali");
});

test("Cocok tidak terkirim ganda; gagal mengaktifkan kembali; Tidak cocok menutup dialog", async () => {
  const m = await open();
  let fail = true;
  await remount(m, base(), { pairing_confirm: () => { if (fail) throw { code: "x", message: "Gagal kirim" }; } });
  asked(m, prompt());
  const acc = () => q(m, '[data-action="pair-accept"]');
  assert.equal(acc().getAttribute("aria-disabled"), "true");
  acc().click();
  assert.equal(cmds(m, "pairing_confirm").length, 0, "nothing was selected");
  q(m, '[data-preset="files"]').click();
  assert.ok(!acc().hasAttribute("aria-disabled"));
  acc().click(); acc().click();
  assert.equal(cmds(m, "pairing_confirm").length, 1);
  assert.equal(acc().getAttribute("disabled"), "");
  await tick();
  assert.equal(q(m, '[data-device-status]').textContent, "Gagal kirim");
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
  const m = await open(s);
  assert.equal(q(m, `[data-peer="${P3}"] [data-field="name"]`).textContent, evil);
  assert.equal(qa(m, "img").length, 0);
  assert.match(q(m, `[data-peer="${P3}"] [data-field="caps"]`).textContent, /unknown/);
  m.ipc.emit(PAIRING, prompt({ name: evil }));
  assert.equal(qa(m, "img").length, 0);
  assert.equal(q(m, '[data-field="peer_name"]').textContent, `Computer name: ${evil}`);
});

test("errors without detail use the English fallback", async () => {
  const m = await open();
  await remount(m, base(), { peer_disconnect: () => { throw {}; } });
  q(m, `[data-peer="${P3}"] [data-action="disconnect"]`).click();
  await tick();
  assert.equal(q(m, '[data-device-status]').textContent, "Something went wrong.");
});

test("fokus pulih setelah render ulang", async () => {
  mock.timers.enable({ apis: ["Date", "setInterval"], now: 1795949950000 });
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); };
  try {
    const m = await open();
    m.panel.showDevice(P3);
    const details = () => q(m, `[data-peer="${P3}"] [data-pane="diagnostics"]`);
    assert.ok(!details().hasAttribute("open"));
    details().setAttribute("open", "");
    const old = q(m, `[data-peer="${P3}"] [data-option="auto_connect"]`);
    old.closest = (sel) => (sel === "[data-peer]" ? q(m, `[data-peer="${P3}"]`) : null);
    m.root.ownerDocument.activeElement = old;
    focused.length = 0;
    const renamed = base();
    renamed.peers[0].name = "Office desktop";
    m.panel.update(renamed);
    assert.ok(details().hasAttribute("open"), "an open section survives a state update");
    assert.equal(q(m, '[id="dev-h-peers"]').textContent, "Office desktop");
    assert.ok(!q(m, `[data-peer="${P2}"] [data-pane="diagnostics"]`).hasAttribute("open"));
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
  asked(m, prompt({ code: "135790" }));
  m.panel.update(base());
  m.root.hidden = false;
  assert.equal(q(m, '[data-field="code"]').textContent, "135790");
  assert.ok(q(m, '[data-action="pair-accept"]') && q(m, '[data-action="pair-reject"]'));
  approve(m);
  await tick();
  assert.equal(cmds(m, "pairing_confirm")[0].args.attempt, 3);
});

test("M-2: hasil gagal tanpa prompt (pair_with -> attempt 7) tetap tampil; notify hanya bila panel tersembunyi", async () => {
  const seen = [];
  const m = await open(base(), { notify: (t, o) => seen.push([t, o]) });
  await remount(m, base(), { pair_with: () => ({ attempt: 7 }) });
  (await withConnect(m)).pair("Linux Laptop").click();
  await tick();
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 7, ok: false, peer: null, why: "closed" });
  const closed = q(m, '[data-device-status]').textContent;
  assert.match(closed, /too late.*Connect a computer/);
  // Panel terlihat: baris status sudah diumumkan; pemberitahuan shell tidak menggandakannya.
  assert.deepEqual(seen, []);
  m.root.hidden = true;
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 7, ok: false, peer: null, why: "closed" });
  assert.deepEqual(seen, [], "repeat delivery does not trigger another announcement");
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 8, ok: false, peer: null, why: "closed" });
  assert.deepEqual(seen.at(-1), [closed, { panel: "devices", help: "pairing" }]);
  m.root.hidden = false;
  assert.ok(!q(m, '[role="dialog"]'));
  assert.ok(!q(m, '[data-get-help="pairing"]').closest("[hidden]"));
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 9, ok: true, peer: P3, why: null });
  assert.equal(q(m, '[data-device-status]').textContent, "Pairing succeeded");
  assert.ok(!q(m, '[data-get-help="pairing"]'), "help goes away with the failure");
});

test("M-2: hasil attempt lain tidak menutup dialog yang sedang terbuka", async () => {
  const m = await open();
  m.ipc.emit(PAIRING, prompt({ attempt: 3 }));
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 7, ok: false, peer: null, why: "rejected" });
  assert.ok(q(m, '[role="dialog"]'));
  assert.equal(q(m, '[data-device-status]').textContent, "", "ignore unrelated results during an active request");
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

// A late reply can arrive after a second edit or an entirely new pairing.
async function unconfirmedChange(t, group = "permission", handlers = {}) {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const s = localState();
  const p = s.peers[0];
  p.my_perms.control = false;
  p.my_perms.files_receive = true;
  p.options = { ...p.options, auto_connect: false, files: { accept_direct: false } };
  const field = group === "permission" ? "control" : group === "file" ? "accept_direct" : "auto_connect";
  const saves = [];
  const save = args => new Promise((resolve, reject) => saves.push({ args, resolve, reject }));
  const m = await open(s);
  const probe = { reads: 0 };
  m.ctx.state = {
    get: () => s,
    async refresh() {
      probe.reads++;
      if (probe.read) return probe.read();
      m.panel.update(structuredClone(s));
    },
  };
  await remount(m, s, { ...NOOPS, peer_set_perms: save, peer_set_options: save, ...handlers });
  t.after(() => m.panel.unmount());
  const row = () => q(m, '[data-peer="' + P3 + '"]');
  const box = () => row().querySelector('[data-' + (group === "permission" ? "perm" : "option") + '="' + field + '"]');
  const edit = value => {
    const input = box();
    assert.ok(input && !input.disabled);
    input.checked = value;
    input.dispatch("change");
  };
  const apply = n => {
    const { args } = saves[n];
    if (group === "permission") p.my_perms = args.perms;
    else if (group === "file") p.options.files = args.files;
    else p.options.auto_connect = args.auto_connect;
  };
  const expire = async () => { t.mock.timers.tick(5001); await tick(); };
  return { m, s, saves, row, box, edit, apply, expire, probe };
}

for (const group of ["permission", "file", "option"]) {
  test("an observed save releases a queued undo when the reply is lost " + group, async t => {
    const { m, s, saves, box, edit, apply, expire, probe } = await unconfirmedChange(t, group);
    edit(true);
    edit(false);
    assert.equal(saves.length, 1);
    apply(0);
    m.panel.update(structuredClone(s));
    assert.ok(!box().checked);
    t.mock.timers.tick(4999);
    assert.equal(saves.length, 1);
    await expire();
    assert.equal(probe.reads, 1);
    assert.equal(saves.length, 2, "send only the user's unsent undo after confirming the first write");
    apply(1);
    saves[1].resolve();
    await tick();
    m.panel.update(structuredClone(s));
    assert.ok(!box().checked);
    saves[0].reject({ message: "Old write" });
    await tick();
    await expire();
    assert.equal(saves.length, 2);
    assert.equal(probe.reads, 1);
    assert.doesNotMatch(q(m, '[data-device-status]').textContent, /Old write/);
  });
}

test("an unconfirmed change cannot leave an optimistic grant or replay it after a late reply", async t => {
  const { m, saves, box, edit, expire, probe } = await unconfirmedChange(t);
  edit(true);
  await expire();
  assert.equal(probe.reads, 1);
  assert.equal(saves.length, 1);
  assert.equal(box().checked, false);
  assert.match(q(m, '[data-device-status]').textContent, /could not confirm/i);
  edit(true);
  assert.equal(saves.length, 2, "a deliberate retry is possible");
  saves[0].resolve();
  await tick();
  assert.equal(saves.length, 2);
  assert.ok(box().checked);
});

test("an unconfirmed change keeps repeat pairing on hold until a saved permission can be read", async t => {
  const { m, saves, box, edit, apply, expire, probe } = await unconfirmedChange(t);
  edit(true);
  saves[0].resolve();
  await tick();
  asked(m, prompt({ fingerprint: P3, supports_requests: true }));
  m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { control: true } });
  assert.ok(q(m, '[data-action="pair-accept"]').disabled);
  apply(0);
  await expire();
  assert.equal(probe.reads, 1);
  assert.ok(!q(m, '[data-action="pair-accept"]').disabled);
  assert.ok(box().checked);
  assert.equal(saves.length, 1);
});

test("an unconfirmed change offers a read-only recheck and never submits an abandoned edit", async t => {
  const { m, s, saves, row, box, edit, expire, probe } = await unconfirmedChange(t);
  edit(true);
  edit(false);
  probe.read = () => { throw new Error("Offline"); };
  await expire();
  const check = () => row().querySelector('[data-action="check-settings"]');
  assert.ok(check());
  assert.ok(box().disabled);
  assert.match(row().querySelector('[data-field="save-warning"]').textContent, /could not confirm/i);
  let complete;
  probe.read = () => new Promise(resolve => { complete = resolve; });
  check().click();
  check().click();
  assert.equal(probe.reads, 2);
  saves[0].resolve();
  await tick();
  assert.equal(saves.length, 1);
  m.panel.update(structuredClone(s)); // The same values in a fresh event are still evidence.
  complete();
  await tick();
  assert.ok(!check());
  assert.ok(!box().checked && !box().disabled);
  assert.equal(saves.length, 1);
  assert.match(saveErrorFor(m, P3), /could not confirm/i);
  s.peers[0].my_perms.control = true;
  m.panel.update(structuredClone(s));
  assert.ok(box().checked);
  assert.match(saveErrorFor(m, P3), /could not confirm/i, "a late grant cannot silently hide the warning");
  assert.equal(saves.length, 1);
});

test("an unconfirmed change cannot cross an unpair, a newly paired peer or an unmount", async t => {
  const { m, s, saves, edit, expire, probe } = await unconfirmedChange(t);
  edit(true);
  edit(false);
  m.panel.update({ ...s, peers: [] });
  m.panel.update(structuredClone(s));
  await expire();
  assert.equal(probe.reads, 0);
  assert.equal(saves.length, 1);
  edit(true);
  m.panel.unmount();
  await expire();
  assert.equal(probe.reads, 0);
  assert.equal(saves.length, 2);
});

test("unverified device settings keep keyboard focus on the safe recovery action", () => withDom(async focused => {
  const s = localState();
  let fail = true;
  const m = await open(s);
  try {
    m.ctx.state = { get: () => s, refresh: async () => {
      if (fail) throw new Error("No response");
      m.panel.update(structuredClone(s));
    } };
    await remount(m, s, { peer_set_perms: () => new Promise(() => {}) });
    const row = () => q(m, '[data-peer="' + P3 + '"]');
    const box = m.panel.showDevice(P3, "control");
    m.doc.activeElement = box;
    mock.timers.enable({ apis: ["setTimeout"] });
    box.checked = false;
    box.dispatch("change");
    assert.match(row().querySelector('[data-field="change-status"]').textContent, /Saving changes/);
    mock.timers.tick(5001);
    await tick();
    const check = row().querySelector('[data-action="check-settings"]');
    assert.ok(check && focused.at(-1) === check);
    assert.ok(m.panel.showDevice(P3, "control") === check);
    assert.ok(m.panel.showClipboardPermission(P3, "read") === check);
    fail = false;
    m.doc.activeElement = check;
    check.click();
    await tick();
    // Back to the switches that can be changed again, never to Forget.
    assert.ok(focused.at(-1) === row().querySelector("[data-perm]"));
    assert.doesNotMatch(row().querySelector('[data-field="change-status"]').textContent, /Saving changes/);
  } finally { m.panel.unmount(); mock.timers.reset(); }
}));

test("the device change indicator stays visible through redraws until confirmation", async t => {
  const { m, row, box, edit, saves, s, apply } = await unconfirmedChange(t);
  const status = () => row().querySelector('[data-field="change-status"]').textContent;
  edit(true);
  assert.match(status(), /Saving changes/);
  assert.ok(box().checked);
  s.peers[0].name = "New label";
  m.panel.update(structuredClone(s));
  assert.match(status(), /Saving changes/);
  apply(0);
  m.panel.update(structuredClone(s));
  assert.doesNotMatch(status(), /Saving changes/);
  saves[0].resolve();
  await tick();
  assert.ok(box().checked);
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
  assert.equal(q(m, '[data-device-status]').textContent, "Save failed");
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
  assert.equal(q(m, '[data-device-status]').textContent, "Could not undo");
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
  assert.equal(q(m, '[data-device-status]').textContent, "");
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
  assert.equal(q(m, '[data-device-status]').textContent, "failed");
});

test("M-3: opsi beruntun memuat keduanya; opsi gagal dikembalikan", async () => {
  const m = await open();
  const row = () => q(m, `[data-peer="${P3}"]`);
  const a = row().querySelector('[data-option="auto_connect"]'); a.checked = false; a.dispatch("change");
  const b = row().querySelector('[data-option="swap_ctrl_cmd"]'); b.checked = false; b.dispatch("change");
  await tick();
  assert.deepEqual(cmds(m, "peer_set_options")[1].args, {
    peer: P3, auto_connect: false, swap_ctrl_cmd: false, before: { auto_connect: false, swap_ctrl_cmd: true },
  });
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
    asked(m, prompt());
    const last = focused.at(-1);
    assert.equal(last.getAttribute("role"), "dialog");
    assert.ok(!focused.some((e) => e.getAttribute("data-action") === "pair-accept"));
    await tick();
    assert.equal(cmds(m, "pairing_confirm").length, 0);
  });
});

test("m-6: fokus pulih untuk kembali dan lupakan", async () => {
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
      assert.ok(!q(m, '[data-action="focus-local"]'));
      // Open the computer first. Controls on a hidden page cannot take focus.
      m.panel.showDevice(P3);
      q(m, `[data-peer="${P3}"] [data-action="forget"]`).click();
      check(() => q(m, '[data-action="forget-confirm"]'), "Yes, forget computer");
      check(() => q(m, '[data-action="forget-cancel"]'), "Cancel");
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
  assert.equal(q(m, '[data-device-status]').textContent, "attempt tidak dikenal");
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
    asked(m, event);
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
    approve(m);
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
    asked(m, prompt({ supports_requests: true }));
    m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { files: true, clipboard: true } });
    q(m, '[data-preset="text"]').click();
    approve(m);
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
    approve(m);
    assert.deepEqual(cmds(m, "pairing_confirm")[1].args, cmds(m, "pairing_confirm")[0].args);
    m.panel.unmount();
  }
});

test("a late command failure cannot restore a closed dialog after a final pairing result", async () => {
  const m = await open();
  let reject;
  await remount(m, base(), { pairing_confirm: () => new Promise((_, fail) => { reject = fail; }) });
  asked(m, prompt());
  approve(m);
  q(m, '[data-action="pair-close"]').click();
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: false, why: "expired" });
  reject({ message: "Late failure" });
  await tick();
  assert.ok(!q(m, '[role="dialog"]'));
  assert.match(q(m, '[data-device-status]').textContent, /code expired/);
  m.panel.unmount();
});

test("a previous pairing response cannot unlock or overwrite a newer confirmation", async () => {
  const m = await open();
  const failures = [];
  await remount(m, base(), { pairing_confirm: () => new Promise((_, reject) => failures.push(reject)) });
  asked(m, prompt());
  approve(m);
  q(m, '[data-action="pair-close"]').click();
  asked(m, prompt({ attempt: 4, initiator: true }));
  approve(m);
  failures[0]({ message: "Old error" });
  await tick();
  assert.ok(qa(m, "[data-dperm]").every((input) => input.disabled));
  assert.equal(q(m, "[data-pair-error]").textContent, "");
  assert.doesNotMatch(q(m, '[data-device-status]').textContent, /Old error/);
  assert.equal(cmds(m, "pairing_confirm").length, 2);
  m.panel.unmount();
});

test("pairing stays open for Escape from an input method, a held key or another control", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  m.ipc.emit(PAIRING, prompt());
  focusDialog(m);
  const dialog = q(m, '[role="dialog"]');
  for (const event of [{ isComposing: true }, { keyCode: 229 }, { repeat: true }, { defaultPrevented: true }]) {
    const key = { ...ESC(), ...event };
    m.root.ownerDocument.dispatch("keydown", key);
    await tick();
    assert.equal(cmds(m, "pairing_confirm").length, 0);
    assert.ok(!key.flag.p);
    assert.ok(q(m, '[role="dialog"]') === dialog, "the same pairing dialog remains open");
  }
  m.root.ownerDocument.dispatch("keydown", ESC());
  await tick();
  assert.deepEqual(cmds(m, "pairing_confirm").map(c => c.args.accept), [false]);
});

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
  asked(m, prompt());
  assert.ok(!q(m, '[data-action="pair-close"]'));
  approve(m);
  assert.equal(q(m, '[data-action="pair-accept"]').getAttribute("disabled"), "");
  assert.equal(q(m, '[data-action="pair-reject"]').getAttribute("disabled"), "");
  focusDialog(m);
  m.root.ownerDocument.dispatch("keydown", { key: "Escape" });
  assert.ok(!q(m, '[role="dialog"]'));
  assert.equal(cmds(m, "pairing_confirm").length, 1);
  asked(m, prompt({ attempt: 5 }));
  approve(m);
  q(m, '[data-action="pair-close"]').click();
  assert.ok(!q(m, '[role="dialog"]'));
});

test("m-7: Tab dan Shift+Tab terkurung di dalam dialog", async () => {
  await withDom(async (focused) => {
    const m = await open();
    const doc = m.root.ownerDocument;
    asked(m, prompt());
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
  const row = q(m, `[data-peer="${P3}"]`);
  const theirs = Object.fromEntries(row.querySelectorAll("[data-their]").map(e => [e.getAttribute("data-their"), e.textContent]));
  // This computer allows everything, so only the other side can be missing.
  assert.deepEqual(theirs, { control: "Not allowed there", broadcast: "Not allowed there",
    clip_read: "Off on the other computer", clip_write: "Off on the other computer", files_send: "Allowed", files_receive: "Allowed" });
  assert.ok(row.querySelector('[data-field="their-access-hint"]'));
  const columns = row.querySelectorAll('th[scope="col"]').map(th => th.children.map(c => c.textContent).join(""));
  assert.deepEqual(columns, ["Office PC →  to This computer", "This computer →  to Office PC"]);
  s.peers[0].their_perms = null;
  m.panel.update(s);
  assert.equal(q(m, `[data-peer="${P3}"] [data-their="control"]`).textContent, "Checking…");
});

test("the access table shows both directions and follows a switch at once", async () => {
  const s = localState();
  s.peers[0].their_perms = Object.fromEntries(Object.keys(s.peers[0].my_perms).map(k => [k, true]));
  const m = await open(s);
  const row = q(m, `[data-peer="${P3}"]`);
  const state = key => row.querySelector(`[id="dev-access-${key}-${P3}"]`).textContent;
  assert.equal(row.querySelectorAll("[data-perm]").length, 6);
  for (const input of row.querySelectorAll("input")) {
    assert.equal(input.getAttribute("role"), "switch", "one kind of control on the whole page");
  }
  assert.equal(state("control"), "Allowed");
  const control = row.querySelector('[data-perm="control"]');
  control.checked = false;
  control.dispatch("change");
  assert.equal(state("control"), "Off");
  assert.equal(state("broadcast"), "Needs mouse and keyboard", "broadcast input cannot arrive without control");
  await tick();
  assert.equal(cmds(m, "peer_set_perms")[0].args.perms.control, false);
  m.panel.unmount();
});

test("one computer gets its own page, and All computers returns to its row", () => withDom(async focused => {
  const s = localState();
  const m = await open(s);
  const row = id => q(m, `[data-peer="${id}"]`);
  const page = id => row(id).querySelector('[data-pane="access"]').parent;
  const title = () => q(m, '[id="dev-h-peers"]').textContent;
  const back = q(m, '[data-action="all-computers"]');
  assert.equal(title(), "Your computers");
  assert.ok(back.hidden && page(P3).hidden && page(P2).hidden);
  row(P3).querySelector('[data-action="details"]').click();
  assert.equal(title(), "Office PC");
  assert.ok(focused.at(-1) === q(m, '[id="dev-h-peers"]'));
  assert.ok(!back.hidden && !page(P3).hidden && row(P2).hidden);
  assert.ok(row(P3).querySelector('[data-action="details"]').hidden);
  assert.ok(row(P3).querySelector('[data-field="name"]').hidden, "the title already names it");
  // Sections most people set once start closed and say what is on.
  assert.ok(!row(P3).querySelector('[data-pane="shortcuts"]').hasAttribute("open"));
  assert.ok(row(P3).querySelector('[data-field="shortcuts-state"]').textContent);
  assert.match(row(P3).querySelector('[data-field="diagnostics-state"]').textContent, /^Connects/);
  back.click();
  assert.equal(title(), "Your computers");
  assert.ok(back.hidden && !row(P2).hidden && page(P3).hidden);
  assert.ok(focused.at(-1) === row(P3).querySelector('[data-action="details"]'));
  m.panel.showPage(P2);
  assert.equal(m.panel.page, P2);
  // The page closes by itself when its computer is no longer paired.
  m.panel.update({ ...s, peers: s.peers.filter(p => p.id !== P2) });
  assert.ok(m.panel.page === null);
  assert.equal(title(), "Your computers");
  m.panel.unmount();
}));

test("the slower route notice opens the connection section of that computer", async () => {
  const m = await open(localState());
  const target = m.panel.showDevice(P3, undefined, true);
  const pane = q(m, `[data-peer="${P3}"] [data-pane="diagnostics"]`);
  assert.ok(target === pane.querySelector("summary"));
  assert.ok(pane.hasAttribute("open"));
  assert.equal(m.panel.page, P3);
  m.panel.unmount();
});

test("Pairing uses English terminology in visible and accessible labels", async () => {
  const s = base(); s.peers[0].pending_pair = true;
  s.pairing = { open_until: null, attempts_left: 0, closed_reason: "closed" };
  const m = await open(s);
  m.ipc.emit(PAIRING, prompt({ initiator: true }));
  assert.equal(q(m, '[data-state="pending"]').textContent, "Waiting for pairing confirmation");
  const dialog = q(m, '[role="dialog"]');
  assert.equal(dialog.querySelector('[id="dev-dlg-title"]').textContent, "Compare the pairing codes");
  const digits = dialog.querySelector('[data-field="code"]');
  assert.equal(digits.getAttribute("aria-hidden"), "true");
  assert.equal(digits.parent.querySelector('[class="sr-only"]').textContent, "Pairing code 4 8 2 9 1 3");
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
    assert.ok(q(m, '[data-action="pair-match"]').getAttribute("aria-disabled") === null);
    m.ipc.emit(PAIRING, prompt({ attempt: 3 })); // the same attempt is not a replacement
    assert.ok(q(m, '[data-field="changed_note"]') === null);
    asked(m, prompt({ attempt: 4, name: "Lain", code: "111111" }));
    assert.ok(q(m, '[data-field="changed_note"]') !== null);
    const match = q(m, '[data-action="pair-match"]');
    assert.equal(match.getAttribute("aria-disabled"), "true");
    assert.ok(!match.hasAttribute("disabled"), "a disabled button would drop the focus to the body");
    match.click();
    assert.ok(!q(m, '[data-action="pair-accept"]'), "a click for the old code opened the access step");
    mock.timers.tick(999);
    assert.equal(q(m, '[data-action="pair-match"]').getAttribute("aria-disabled"), "true");
    mock.timers.tick(1);
    assert.ok(q(m, '[data-action="pair-match"]').getAttribute("aria-disabled") === null);
    matched(m);
    approve(m);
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
    asked(m, prompt({ attempt: 3 }));
    asked(m, prompt({ attempt: 4 }));
    mock.timers.tick(600);
    asked(m, prompt({ attempt: 5 }));
    mock.timers.tick(500); // the hold for attempt 4 is over, the one for attempt 5 is not
    assert.equal(q(m, '[data-action="pair-match"]').getAttribute("aria-disabled"), "true");
    mock.timers.tick(500);
    assert.ok(q(m, '[data-action="pair-match"]').getAttribute("aria-disabled") === null);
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
  const label = (k) => row.querySelector(`[data-perm="${k}"]`).getAttribute("aria-label");
  assert.equal(label("control"), "Allow Office PC to control this computer");
  assert.equal(label("files_send"), "Allow this computer to send files to Office PC");
  assert.equal(label("files_receive"), "Allow Office PC to send files to this computer");

  asked(m, prompt());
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
  assert.ok(diagnostics().hasAttribute("open") && !row().querySelector('[data-pane="shortcuts"]').hasAttribute("open"));
  const cancel = row().querySelector("[data-connection]");
  assert.ok(!cancel.closest("details"));
  assert.equal(cancel.textContent, "Cancel connection attempt");
  assert.ok(m.panel.showDevice(P2) === row().querySelector("[data-connection]"));
  row().querySelector('[data-action="disconnect"]').click();
  await tick();
  assert.deepEqual(cmds(m, "peer_disconnect").at(-1).args, { peer: P2 });
  // Percobaan gagal atau dihentikan: engine melaporkan connecting false, tombol hilang.
  m.panel.update(base());
  assert.ok(!row().querySelector('[data-action="disconnect"]'));
  assert.equal(row().querySelector('[data-field="status"]').textContent, "Disconnected");
});

for (const [action, peer, op] of [["Reconnect", P2, "peer_connect"], ["Disconnect", P3, "peer_disconnect"]]) {
  test(action + " recovers a lost reply without a second command and ignores the old failure", async t => {
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const s = localState(), m = await open(s);
    t.after(() => m.panel.unmount());
    const writes = [];
    let reads = 0;
    m.ctx.state = { get: () => s, refresh: async () => { reads++; m.panel.update(structuredClone(s)); } };
    await remount(m, s, { [op]: () => new Promise((resolve, reject) => writes.push({ resolve, reject })) });
    const link = () => q(m, `[data-peer="${peer}"] [data-connection]`);
    link().click();
    t.mock.timers.tick(4999);
    assert.equal(reads, 0);
    assert.equal(link().getAttribute("aria-busy"), "true");
    link().click();
    t.mock.timers.tick(1);
    await tick();
    assert.equal(writes.length, 1);
    assert.equal(reads, 1);
    assert.ok(!link().hasAttribute("aria-busy"));
    assert.ok(!link().hasAttribute("aria-disabled"));
    assert.match(q(m, '[data-device-status]').textContent, /could not confirm.*connection/i);
    link().click();
    writes[0].reject({ message: "Late connection error" });
    await tick();
    assert.equal(writes.length, 2);
    assert.equal(link().getAttribute("aria-disabled"), "true");
    assert.equal(q(m, '[data-device-status]').textContent, "");
    writes[1].resolve();
    await tick();
    assert.equal(link().getAttribute("aria-busy"), "true");
    const next = structuredClone(s);
    const remote = next.peers.find(p => p.id === peer);
    remote.online = !remote.online;
    remote.connecting = false;
    m.panel.update(next);
    t.mock.timers.tick(5001);
    assert.equal(reads, 1);
    assert.ok(!link().hasAttribute("aria-disabled"));
  });
}

test("a connection check respects a new phase, an intervening retry and unmount", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const s = localState(), m = await open(s);
  const reads = [];
  m.ctx.state = { get: () => s, refresh: () => new Promise(resolve => reads.push(resolve)) };
  const hang = () => new Promise(() => {});
  await remount(m, s, { peer_connect: hang, peer_disconnect: hang });
  const link = () => q(m, `[data-peer="${P2}"] [data-connection]`);
  link().click();
  t.mock.timers.tick(5001);
  assert.equal(reads.length, 1);
  s.peers[1].connecting = true;
  m.panel.update(s);
  link().click();
  reads[0]();
  await tick();
  assert.equal(link().getAttribute("aria-busy"), "true");
  assert.equal(q(m, '[data-device-status]').textContent, "");
  m.panel.unmount();
  t.mock.timers.tick(5001);
  assert.equal(reads.length, 1);
});

test("a connection check failure releases the action for a deliberate retry", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const s = localState(), m = await open(s);
  t.after(() => m.panel.unmount());
  m.ctx.state = { get: () => s, refresh: async () => { throw new Error("offline"); } };
  await remount(m, s, { peer_connect: () => new Promise(() => {}) });
  const link = () => q(m, `[data-peer="${P2}"] [data-connection]`);
  link().click();
  t.mock.timers.tick(5001);
  await tick();
  assert.ok(!link().hasAttribute("aria-disabled"));
  assert.match(q(m, '[data-device-status]').textContent, /could not confirm.*connection/i);
  assert.equal(cmds(m, "peer_connect").length, 1);
});

test("a double click on Reconnect cannot cancel the new connection", async t => {
  const s = localState(), m = await open(s);
  t.after(() => m.panel.unmount());
  const link = () => q(m, `[data-peer="${P2}"] [data-connection]`);
  link().dispatch("click", { detail: 1 });
  s.peers[1].connecting = true;
  m.panel.update(structuredClone(s));
  link().dispatch("click", { detail: 2 });
  assert.equal(cmds(m, "peer_connect").length, 1);
  assert.equal(cmds(m, "peer_disconnect").length, 0);
  link().dispatch("click", { detail: 1 });
  assert.equal(cmds(m, "peer_disconnect").length, 1);
});

test("forget requires a fresh decision on the currently displayed peer", async t => {
  const s = localState(), m = await open(s);
  t.after(() => m.panel.unmount());
  const action = a => q(m, `[data-peer="${P3}"] [data-action="${a}"]`);
  action("forget").click();
  const old = action("forget-confirm");
  old.dispatch("click", { detail: 2 });
  assert.equal(cmds(m, "peer_forget").length, 0);
  action("forget-cancel").click();
  action("forget").click();
  old.click();
  assert.equal(cmds(m, "peer_forget").length, 0);
  const current = action("forget-confirm");
  current.click();
  current.click();
  assert.equal(cmds(m, "peer_forget").length, 1);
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
  assert.equal(q(m, '[data-device-status]').textContent, "");
  assert.equal(link().textContent, "Cancel connection attempt");
  m.panel.unmount();
}));

test("Reconnect does not announce a connection on command acknowledgement alone", async () => {
  const s = localState(), m = await open(s);
  const reconnect = q(m, `[data-peer="${P2}"] [data-connection]`);
  reconnect.click();
  await tick();
  assert.equal(q(m, '[data-device-status]').textContent, "");
  assert.equal(q(m, `[data-peer="${P2}"] [data-field="status"]`).textContent, "Disconnected");
  assert.equal(reconnect.getAttribute("aria-disabled"), "true");
  await remount(m, s, { peer_connect() { throw { message: "Could not reconnect" }; } });
  q(m, `[data-peer="${P2}"] [data-connection]`).click();
  await tick();
  assert.equal(q(m, '[data-device-status]').textContent, "Could not reconnect");
  s.peers[1].online = true;
  m.panel.update(s);
  assert.equal(q(m, '[data-device-status]').textContent, "");
  assert.equal(q(m, `[data-peer="${P2}"] [data-field="status"]`).textContent, "Connected");
  m.panel.unmount();
});

test("tombol Kendalikan yang nonaktif tidak mengirim focus_set", async () => {
  const m = await open(localState()); // fixture: PC Kantor belum mengizinkan kendali
  q(m, `[data-peer="${P3}"] [data-action="focus"]`).click();
  await tick();
  assert.equal(cmds(m, "focus_set").length, 0);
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
  const m = await open(s);
  const permission = q(m, '[data-perm="control"]');
  const link = q(m, '[data-connection]');
  const s2 = structuredClone(s);
  s2.transfers = (s2.transfers ?? []).map((t) => ({ ...t, done: (t.done ?? 0) + 1 }));
  s2.clipboard.status = "sending";
  m.panel.update(s2);
  assert.ok(q(m, '[data-perm="control"]') === permission);
  assert.ok(q(m, '[data-connection]') === link);
});

test("galat saat baris status tergulir keluar layar tampil sebagai pemberitahuan, diumumkan sekali", async () => {
  const seen = [];
  const s = base();
  const m = await open(s, { notify: (t, o) => seen.push([t, o]) });
  const status = q(m, 'p[class="dev-status"]');
  status.getBoundingClientRect = () => ({ top: -486, bottom: -466 }); // tergulir ke atas
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 9, ok: false, peer: null, why: "target_window_closed" });
  assert.equal(seen.length, 1);
  assert.match(seen[0][0], /isn’t accepting requests/);
  assert.equal(status.getAttribute("aria-live"), "off", "baris status tidak ikut mengumumkan");
  assert.match(status.textContent, /isn’t accepting requests/);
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
  assert.match(seen[0][0], /isn’t accepting requests/);
  // Baris status kosong tidak tampil (0 × 0); sesudah teks ditulis ia terlihat: tanpa pemberitahuan,
  // diumumkan lewat baris status. Pemberitahuan percobaan sebelumnya ditarik.
  main.getBoundingClientRect = () => ({ top: 10, bottom: 552 });
  status.getBoundingClientRect = () => (status.textContent ? { top: 89, bottom: 109 } : { top: 0, bottom: 0 });
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 10, ok: false, peer: null, why: "failed" });
  assert.equal(seen.length, 1, "tidak ada pemberitahuan baru");
  assert.deepEqual(dismissed, [1], "petunjuk percobaan pertama ditarik");
  assert.equal(status.getAttribute("aria-live"), "polite");
  assert.match(status.textContent, /^Pairing did not finish.*Check.*connection/);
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
  assert.ok(!focus(P2), "disconnected computer does not receive a broadcast");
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
  assert.match(note.textContent, /Connect a compatible computer/);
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
  const linux = await open({ ...s, backends: { session: "x11" } }, { os: "linux" });
  assert.match(linux.root.querySelector('[data-hint="controller"]').textContent, /to use your mouse and keyboard on another computer/);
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
  assert.match(label().textContent, /Not yet verified on real computers/);
  assert.ok(q(m, `[data-peer="${p.id}"] [data-state="pending"]`));
  s.support[0].status = "passed";
  m.panel.update(s);
  assert.ok(label() === null);
  p.route.kind = "tailscale";
  m.panel.update(s);
  assert.match(label().textContent, /Not yet verified/);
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

test("Devices resolves peer and both clipboard permission shortcuts by stable identity", async () => {
  const s = localState();
  s.peers[1].name = s.peers[0].name;
  const m = await open(s);
  const row = id => q(m, `[data-peer="${id}"]`);
  assert.ok(m.panel.showDevice(P2) === row(P2).querySelector('[data-action="connect"]'));
  assert.equal(m.panel.page, P2);
  for (const direction of ["read", "write"]) {
    assert.ok(m.panel.showClipboardPermission(P2, direction) === row(P2).querySelector(`[data-perm="clip_${direction}"]`));
    assert.ok(!row(P2).hidden && row(P3).hidden);
  }
  assert.ok(m.panel.showDevice(P3) === q(m, '[id="dev-h-peers"]'));
  assert.equal(m.panel.page, P3);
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
    asked(m, e);
    const summary = () => q(m, '[id="dev-pair-summary"]').textContent;
    const pick = key => q(m, `[data-preset="${key}"]`).click();
    const expected = (selected, make = false) => {
      assert.deepEqual(flags(m, "data-dperm"), { ...none, ...selected, ...(initiator ? { make_controller: make } : {}) });
    };
    expected({});
    assert.match(summary(), /Nothing is selected/);
    pick("control");
    expected({ control: !initiator }, initiator);
    assert.match(summary(), initiator ? /other paired computers/ : /Office PC to control this computer/);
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
    pick("control");
    pick("text");
    custom.checked = false;
    custom.dispatch("change");
    expected({});
    pick("files");
    expected(initiator ? { files_send: true } : { files_receive: true });
    assert.match(summary(), initiator ? /send files to Office PC/ : /send files to this computer/);
    assert.doesNotMatch(summary(), /clipboard|control|broadcast/);
    asked(m, e); // repeated event for the same attempt preserves the choice
    assert.equal(q(m, '[data-preset="files"]').getAttribute("aria-pressed"), "true");
    assert.equal(cmds(m, "pairing_confirm").length, 0);
    approve(m);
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
  asked(m, prompt({ initiator: true, supports_requests: true }));
  for (const key of ["control", "files", "text"]) q(m, `[data-preset="${key}"]`).click();
  approve(m);
  const { request, perms, make_controller } = cmds(m, "pairing_confirm")[0].args;
  assert.deepEqual(request, { control: true, clipboard: true, files: true, shared_pointer: false, clipboard_return: false, files_return: false });
  assert.equal(make_controller, false);
  assert.deepEqual(perms, { control: false, broadcast: false, clip_read: true, clip_write: false, files_send: true, files_receive: false });
  m.panel.unmount();
});

test("clipboard and files can go both ways, and the request says so", async () => {
  const s = localState();
  s.peers = [];
  const m = await open(s, { os: "windows" });
  asked(m, prompt({ initiator: true, supports_requests: true }));
  const text = node => node.textContent + node.children.map(text).join("");
  const way = key => text(q(m, `[data-preset="${key}"]`));
  const both = key => q(m, `[data-both="${key}"]`);
  assert.ok(!both("control"), "control has one direction. Shared pointer covers the other");
  assert.match(way("files"), new RegExp(`${s.me.name} → Office PC`));
  assert.equal(both("files").getAttribute("aria-label"), `Both ways, Files also from Office PC to ${s.me.name}`);
  both("files").click();
  assert.match(way("files"), new RegExp(`${s.me.name} ↔ Office PC`));
  assert.equal(q(m, '[data-preset="files"]').getAttribute("aria-pressed"), "true");
  const summary = q(m, '[id="dev-pair-summary"]').textContent;
  assert.match(summary, /send files to Office PC/);
  assert.match(summary, /Allow Office PC to send files/);
  both("text").click();
  // Deselecting the feature ends both directions.
  q(m, '[data-preset="text"]').click();
  assert.equal(both("text").getAttribute("aria-pressed"), "false");
  assert.ok(!Object.entries(flags(m, "data-dperm")).some(([key, on]) => key.startsWith("clip") && on));
  approve(m);
  const { request, perms } = cmds(m, "pairing_confirm")[0].args;
  assert.deepEqual(request, { control: false, clipboard: false, files: true, shared_pointer: false, clipboard_return: false, files_return: true });
  assert.deepEqual(Object.keys(perms).filter(key => perms[key]).sort(), ["files_receive", "files_send"]);
  assert.ok(both("files").disabled);
  m.panel.unmount();
});

test("a request for both ways is named, and nothing is allowed until selected", async () => {
  const s = localState();
  s.peers = [];
  const m = await open(s, { os: "windows" });
  asked(m, prompt({ supports_requests: true }));
  m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { files: true, files_return: true, clipboard: true } });
  assert.deepEqual(qa(m, "[data-preset]").map(b => b.getAttribute("aria-label")), [
    `Clipboard from Office PC to ${s.me.name}, requested`, `Files from Office PC to ${s.me.name}, requested both ways`]);
  assert.ok(Object.values(flags(m, "data-dperm")).every(v => !v));
  // The person can still allow one direction only.
  q(m, '[data-preset="files"]').click();
  assert.deepEqual(Object.entries(flags(m, "data-dperm")).filter(([, on]) => on).map(([key]) => key), ["files_receive"]);
  q(m, '[data-both="files"]').click();
  approve(m);
  const { perms } = cmds(m, "pairing_confirm")[0].args;
  assert.deepEqual(Object.keys(perms).filter(key => perms[key]).sort(), ["files_receive", "files_send"]);
  m.panel.unmount();
});

test("review is bound to the current code, requires explicit consent and can be reduced", async () => {
  const s = localState();
  s.peers = [];
  const m = await open(s, { os: "windows" });
  const e = prompt({ supports_requests: true });
  const review = { type: "pairing_review", attempt: e.attempt, request: { control: true, clipboard: true, files: true, shared_pointer: false } };
  asked(m, e);
  m.ipc.emit(PAIRING, { ...review, attempt: 99 });
  const accept = () => q(m, '[data-action="pair-accept"]');
  assert.equal(accept().disabled, true);
  assert.match(q(m, '[id="dev-pair-summary"]').textContent, /up to 2 minutes to review/);
  accept().click();
  assert.equal(qa(m, "[data-preset]").length, 0);
  m.ipc.emit(PAIRING, review);
  assert.equal(q(m, '[data-field="code"]').textContent, e.code);
  // A request is shown, never selected. Each person allows access themselves.
  assert.ok(Object.values(flags(m, "data-dperm")).every(v => !v));
  assert.deepEqual(qa(m, "[data-preset]").map(b => b.getAttribute("aria-label")),
    ["Mouse & keyboard", "Clipboard", "Files"].map(label => `${label} from Office PC to ${s.me.name}, requested`));
  for (const key of ["control", "files"]) q(m, `[data-preset="${key}"]`).click();
  m.ipc.emit(PAIRING, review);
  asked(m, e);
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
    asked(m, prompt({ supports_requests: true }));
    if (request !== undefined) {
      m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request });
      assert.ok(Object.values(flags(m, "data-dperm")).every(v => !v));
      assert.ok(!q(m, '[data-preset="shared"]'));
      assert.equal(q(m, '[data-action="pair-accept"]').getAttribute("aria-disabled"), "true");
      assert.ok(!q(m, '[data-action="pair-none"]').hidden);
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
  asked(m, prompt({ supports_requests: true }));
  m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { shared_pointer: true } });
  const control = q(m, '[data-dperm="control"]');
  assert.equal(control.checked, false);
  control.checked = true;
  control.dispatch("change");
  const warning = q(m, '[role="dialog"] [aria-live="assertive"]').textContent;
  assert.equal(warning, "Shared pointer isn’t supported on this computer.");
  assert.match(q(m, '[id="dev-pair-summary"]').textContent, /Allow Office PC to control this computer/);
  approve(m);
  assert.equal(cmds(m, "pairing_confirm")[0].args.perms.control, true);
  m.panel.unmount();
});

test("when only the receiver remembers the peer, it compares the request without overwriting grants", async () => {
  const s = localState();
  const saved = s.peers[0].my_perms;
  Object.assign(saved, { control: true, broadcast: true, files_receive: false });
  const m = await open(s);
  asked(m, prompt({ fingerprint: P3, supports_requests: true }));
  const accept = () => q(m, '[data-action="pair-accept"]');
  assert.ok(accept().disabled);
  accept().click();
  m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { files: true } });
  const comparison = key => q(m, `[data-field="${key}"]`).textContent;
  assert.equal(comparison("requested"), "Receive files");
  assert.match(comparison("saved"), /Mouse & keyboard.*Receive broadcasts/);
  assert.doesNotMatch(comparison("saved"), /Receive files/);
  assert.deepEqual(flags(m, "data-dperm"), saved);
  for (const input of qa(m, "[data-dperm]")) if (input.checked) { input.checked = false; input.dispatch("change"); }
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

test("a repeat initiator asks for the directions it shows, never for a reverse grant alone or broadcast", async () => {
  const s = localState();
  Object.assign(s.peers[0].my_perms, {
    control: true, broadcast: true, clip_read: false, clip_write: true, files_send: false, files_receive: true,
  });
  const m = await open(s);
  asked(m, prompt({ fingerprint: P3, supports_requests: true, initiator: true }));
  assert.equal(q(m, '[data-both="files"]').getAttribute("aria-pressed"), "false");
  q(m, '[data-preset="files"]').click();
  assert.equal(q(m, '[data-both="files"]').getAttribute("aria-pressed"), "true");
  approve(m);
  const { request, perms } = cmds(m, "pairing_confirm")[0].args;
  assert.deepEqual(request, { control: false, clipboard: false, files: true, shared_pointer: false, clipboard_return: false, files_return: true });
  assert.deepEqual(perms, { ...s.peers[0].my_perms, files_send: true });
  m.panel.unmount();
});

test("a request without access and a manual confirmation preserve saved access until the user decides", async () => {
  for (const request of [{}, null]) {
    const s = localState();
    const m = await open(s);
    asked(m, prompt({ fingerprint: P3, supports_requests: true }));
    m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request });
    assert.deepEqual(flags(m, "data-dperm"), s.peers[0].my_perms);
    const requested = q(m, '[data-field="requested"]')?.textContent;
    assert.equal(requested, request ? "No access" : undefined);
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
  asked(m, prompt({ fingerprint: P3, supports_requests: true }));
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
      asked(m, prompt({ fingerprint: P3, supports_requests: true }));
      if (early) m.ipc.emit(PAIRING, review);
      assert.equal(q(m, '[data-action="pair-accept"]').disabled, true);
      m.panel.update(s);
      if (!early) m.ipc.emit(PAIRING, review);
      const actual = flags(m, "data-dperm");
      if (known) {
        assert.deepEqual(actual, s.peers[0].my_perms);
        assert.equal(q(m, '[data-field="requested"]').textContent, "Receive files");
        assert.match(q(m, '[id="dev-pair-summary"]').textContent, /replaces the access saved/);
      } else {
        assert.ok(Object.values(actual).every(v => !v));
        assert.deepEqual(qa(m, "[data-preset]").map(b => b.getAttribute("data-preset")), ["files"]);
      }
      assert.equal(cmds(m, "pairing_confirm").length, 0);
      m.panel.unmount();
    }
  }
});

test("partial approval reports unavailable features alongside the actual next step", async () => {
  const s = localState();
  const m = await open(s, { os: "windows" });
  asked(m, prompt({ initiator: true, supports_requests: true }));
  for (const key of ["shared", "text", "files"]) q(m, `[data-preset="${key}"]`).click();
  approve(m);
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
  assert.match(message(), /Turn on “Shared pointer.*on this computer/);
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
    asked(m, prompt({ initiator, fingerprint: P3, supports_requests: true }));
    if (!initiator) m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { shared_pointer: true } });
    q(m, '[data-preset="shared"]').click();
    approve(m);
    const peer = s.peers[0];
    peer.my_perms = cmds(m, "pairing_confirm")[0].args.perms;
    peer.their_perms.control = true;
    assert.equal(peer.my_perms.control, true);
    m.panel.update(s);
    m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: true, peer: P3 });
    const next = q(m, '[data-section="after-pairing"]');
    const message = () => next.querySelector("p").textContent;
    assert.match(message(), /Turn on “Shared pointer” in Settings on both computers/);
    assert.ok(q(m, '[data-hint="controller"]').closest("[hidden]"));
    assert.ok(!next.querySelector('[data-action="next-permissions"]'));
    next.querySelector('[data-action="next-settings"]').click();
    assert.deepEqual(shown, [["settings", { sharedPointer: true }]]);
    s.settings.shared_pointer = true;
    m.panel.update(s);
    assert.match(message(), /On Office PC, check.*Settings.*system permissions/);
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
  asked(m, prompt({ fingerprint: P3, supports_requests: true }));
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
  asked(m, prompt({ supports_requests: true }));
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

test("only a complete comparison can offer an approval or replace a valid dialog", async t => {
  const m = await open();
  t.after(() => m.panel.unmount());
  const malformed = [
    { code: undefined }, { code: "12345" }, { code: "1234567" }, { code: 123456 },
    { code: "12345 " }, { code: "12345\n" }, { code: "123456\n" }, { code: "１２３４５６" },
    { name: null }, { initiator: "false" }, { supports_requests: 1 },
    { fingerprint: [] }, { fingerprint: P3.slice(0, 8) }, { fingerprint: "x".repeat(64) },
  ];
  const compare = (overrides) => m.ipc.emit(PAIRING, prompt({ fingerprint: P3, ...overrides }));
  for (const invalid of malformed) {
    compare(invalid);
    assert.equal(!!q(m, '[role="dialog"]'), false);
  }
  compare({ code: "001234" });
  assert.equal(q(m, '[data-field="code"]').textContent, "001234");
  for (const invalid of malformed) compare({ attempt: 4, ...invalid });
  assert.equal(q(m, '[data-field="code"]').textContent, "001234");
  assert.equal(cmds(m, "pairing_confirm").length, 0);
});

test("a malformed permission review never enables consent or consumes the valid review", async t => {
  const m = await open(localState());
  t.after(() => m.panel.unmount());
  asked(m, prompt({ fingerprint: "b".repeat(64), supports_requests: true }));
  const review = request => m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request });
  const accept = () => q(m, '[data-action="pair-accept"]');
  for (const bad of [undefined, true, 0, "", [], { files: "true" }, { control: 1 },
    { files: true, broadcast: true }, { shared_pointer: true, control: true },
    { files_return: true }, { files: true, clipboard_return: true }]) {
    review(bad);
    assert.ok(accept().disabled);
    accept().click();
  }
  assert.equal(cmds(m, "pairing_confirm").length, 0);
  review({ control: false, clipboard: false, shared_pointer: false, files: true });
  assert.ok(!accept().disabled);
  assert.ok(q(m, '[data-preset="files"]'));
  assert.equal(cmds(m, "pairing_confirm").length, 0);
});

test("a known fingerprint preserves prior grants, never a name or short device code", async () => {
  const s = localState();
  const m = await open(s, { os: "linux" });
  asked(m, prompt({ fingerprint: P3 }));
  assert.deepEqual(flags(m, "data-dperm"), s.peers[0].my_perms);
  assert.match(q(m, '[id="dev-pair-summary"]').textContent, /replaces the access saved/);
  assert.ok(!q(m, '[data-preset="shared"]'));
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: false, why: "expired" });
  asked(m, prompt({ attempt: 4, fingerprint: P3.slice(0, 8) }));
  assert.ok(!q(m, '[role="dialog"]'));
  asked(m, prompt({ attempt: 5, name: s.peers[0].name }));
  assert.ok(q(m, '[role="dialog"]'));
  assert.ok(Object.values(flags(m, "data-dperm")).every(v => !v));
  m.panel.unmount();
});

test("Files only waits for the matching peer after confirmation and opens Sharing without input setup", async () => {
  const s = localState();
  s.peers = [];
  const shown = [];
  const m = await open(s, { os: "macos", show: panel => shown.push(panel) });
  asked(m, prompt({ initiator: true }));
  q(m, '[data-preset="files"]').click();
  approve(m);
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
  m.panel.update({ ...paired, peers: [{ ...paired.peers[0], online: false, connecting: true }] });
  assert.match(next.querySelector("p").textContent, /Connecting to Office PC/);
  assert.ok(!next.querySelector('[data-action="next-transfer"]'));
  assert.ok(next.querySelector('[data-action="next-connect"]'));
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
  asked(m, prompt({ fingerprint: P3 }));
  assert.match(q(m, '[id="dev-pair-none"]').textContent, /removes the access saved/);
  q(m, '[data-action="pair-none"]').click();
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: true, peer: P3 });
  const next = q(m, '[data-section="after-pairing"]');
  const message = () => next.querySelector("p").textContent;
  assert.match(message(), /Checking access/, "the old session still grants control");
  m.panel.update({ ...s, clipboard: { paused: true } });
  assert.match(message(), /Checking access/, "an unrelated update still carries the previous permissions");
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
    assert.match(message(), /Checking access/);
    m.panel.update(s);
    assert.match(message(), /Checking access/, "unrelated state cannot confirm an edit");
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
  asked(m, prompt({ fingerprint: P3, supports_requests: true }));
  m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { control: true } });
  q(m, '[data-preset="control"]').click();
  approve(m);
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
    asked(m, prompt({ fingerprint: P3, supports_requests: true, initiator: true }));
    approve(m);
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
    assert.match(q(m, '[data-device-status]').textContent, /Pairing stopped.*access/);
    assert.ok(q(m, '[data-section="after-pairing"]').hidden);
    m.panel.unmount();
  }
});

test("revoking a grant from the mouse and keyboard preset ends the incoming trial", async () => {
  const s = localState();
  const m = await open(s, { os: "windows" });
  for (const key in s.peers[0].my_perms) s.peers[0].my_perms[key] = false;
  m.panel.update(structuredClone(s));
  asked(m, prompt({ fingerprint: P3, initiator: false }));
  q(m, '[data-preset="control"]').click();
  approve(m);
  s.peers[0].my_perms = cmds(m, "pairing_confirm")[0].args.perms;
  m.panel.update(s);
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: true, peer: P3 });
  const message = () => q(m, '[data-section="after-pairing"] p').textContent;
  assert.match(message(), /try controlling this computer/);
  m.panel.update({ ...s, controlled_by: { peer: P3 } });
  assert.match(message(), /Take back control.*window/);
  assert.doesNotMatch(message(), /tray/);
  s.peers[0].my_perms = { ...s.peers[0].my_perms, control: false };
  m.panel.update(s);
  assert.match(message(), /No access granted/);
  m.panel.unmount();
});

test("an independent broadcast choice explains the control prerequisite without enabling it", async () => {
  const s = localState();
  s.me.controller = false;
  const m = await open({ ...s, peers: [] }, { os: "macos" });
  asked(m, prompt({ fingerprint: P3 }));
  const broadcast = q(m, '[data-dperm="broadcast"]');
  broadcast.checked = true;
  broadcast.dispatch("change");
  assert.match(q(m, '[id="dev-pair-summary"]').textContent, /Broadcast also needs/i);
  approve(m);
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

test("after pairing, one question places the new computer before the first trial", () => withDom(async focused => {
  const s = controlReadyState();
  s.peers[0].their_perms.control = true;
  const shown = [], placed = [];
  let side = "right", finish;
  const sides = ["left", "right", "above", "below"].map(name => ({ side: name, taken: name === "above" ? "Office Linux" : null }));
  const m = await open(s, {
    os: "windows", show: (...args) => shown.push(args),
    sideChoices: id => id === P3 ? { side, sides } : null,
    placeDevice: (id, to) => { placed.push([id, to]); return new Promise(resolve => { finish = resolve; }); },
  });
  asked(m, prompt({ initiator: true }));
  q(m, '[data-preset="control"]').click();
  approve(m);
  s.peers[0].my_perms = cmds(m, "pairing_confirm")[0].args.perms;
  m.panel.update(structuredClone(s));
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: true, peer: P3 });
  const next = q(m, '[data-section="after-pairing"]');
  const text = () => next.querySelector("p").textContent;
  const button = action => next.querySelector(`[data-action="${action}"]`);
  assert.match(text(), /Where is Office PC/);
  assert.ok(!next.querySelector("[data-crossing]"), "the trial waits for the position");
  assert.equal(button("place-right").getAttribute("aria-pressed"), "true");
  assert.match(button("place-above").getAttribute("aria-label"), /occupied by Office Linux/);
  button("place-above").click();
  assert.equal(placed.length, 0);
  button("place-left").click();
  button("place-below").click();
  assert.deepEqual(placed, [[P3, "left"]]);
  assert.equal(button("place-left").getAttribute("aria-busy"), "true");
  assert.ok(focused.at(-1) === button("place-left"));
  m.doc.activeElement = button("place-left");
  side = "left";
  finish(true);
  await tick();
  assert.match(text(), /Updating the screen edges/, "the old edge must not be offered as the trial");
  s.layout.doc.devices[1].x = -1;
  m.panel.update(structuredClone(s));
  assert.ok(button("trial-done"));
  // Changing the position asks again, and choosing the same side needs no write.
  button("next-position").click();
  assert.match(text(), /Where is Office PC/);
  button("place-left").click();
  assert.ok(button("trial-done"));
  button("next-position").click();
  button("place-below").click();
  finish(false);
  await tick();
  assert.match(text(), /Where is|wasn’t saved/);
  assert.equal(placed.length, 2);
  assert.equal(cmds(m, "focus_set").length + cmds(m, "layout_apply").length, 0);
  m.panel.unmount();
}));

test("the position question can be skipped and follows the display editor", async () => {
  const s = controlReadyState();
  s.peers[0].their_perms.control = true;
  let choices = null;
  const m = await open(s, { os: "windows", sideChoices: () => choices, placeDevice: async () => true });
  asked(m, prompt({ initiator: true }));
  q(m, '[data-preset="control"]').click();
  approve(m);
  s.peers[0].my_perms = cmds(m, "pairing_confirm")[0].args.perms;
  m.panel.update(structuredClone(s));
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: true, peer: P3 });
  const next = q(m, '[data-section="after-pairing"]');
  const button = action => next.querySelector(`[data-action="${action}"]`);
  assert.ok(button("trial-done"), "several displays go straight to the trial");
  // The display editor receives the same snapshot after this panel.
  choices = { side: "right", sides: [{ side: "left", taken: null }, { side: "right", taken: null }] };
  m.panel.syncPlacement();
  assert.ok(button("place-right"));
  button("place-skip").click();
  assert.ok(button("trial-done"));
  m.panel.syncPlacement();
  assert.ok(button("trial-done"));
  m.panel.unmount();
});

test("a first control trial requires a real route and never generates input", async () => {
  const s = localState();
  s.peers[0].their_perms.control = true;
  const shown = [];
  const m = await open(s, { os: "macos", show: (panel, opts) => shown.push(opts ? [panel, opts.device ?? opts.inputRoles] : panel) });
  asked(m, prompt({ initiator: true }));
  q(m, '[data-preset="control"]').click();
  approve(m);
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
  m.panel.update({ ...s, backends: { ...s.backends, session: "x11" } });
  assert.match(next.querySelector("p").textContent, /Return to this computer.*right edge/);
  assert.doesNotMatch(next.querySelector("p").textContent, /tray/);
  m.panel.update(s);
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
  asked(m, prompt({ initiator: true, supports_requests: true }));
  assert.equal(q(m, "[data-preset]").getAttribute("data-preset"), "control");
  const shared = q(m, '[data-preset="shared"]');
  const classic = q(m, '[data-preset="control"]');
  const alternate = shared.closest("details");
  assert.ok(alternate && !alternate.hasAttribute("open"));
  assert.equal(alternate.querySelector("summary").textContent, "Shared pointer");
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
  assert.ok(option("on_contact").closest("label").hidden);
  enable("edge_send");
  assert.match(hint(), /Release on the right edge.*Esc/);
  assert.ok(!option("on_contact").closest("label").hidden);
  assert.equal(option("on_contact").checked, false);
  enable("accept_direct");
  await tick();
  const initial = { edge_send: false, cross_screen: false, allow_drop: false, accept_direct: false };
  const edge = { ...initial, edge_send: true };
  assert.deepEqual(cmds(m, "peer_set_options").map(c => c.args), [
    { peer: P3, before: { files: initial }, files: edge },
    { peer: P3, before: { files: edge }, files: { ...edge, accept_direct: true } },
  ]);
  enable("on_contact");
  await tick();
  assert.ok(cmds(m, "peer_set_options").at(-1).args.files.on_contact);
  assert.match(hint(), /right edge.*before you release/);
  enable("cross_screen");
  assert.ok(option("on_contact").closest("label").hidden);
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
  assert.equal(option("on_contact").checked, false);
  assert.ok(!cmds(m, "peer_set_options").at(-1).args.files.on_contact);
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
  assert.match(row.querySelector('[data-action="drag-permissions"]').textContent, /Open System permissions/);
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

test("the displayed review clock follows the current attempt and starts after the request arrives", async t => {
  const now = 1795949950000;
  t.mock.timers.enable({ apis: ["Date", "setInterval"], now });
  const s = localState();
  const m = await open(s);
  t.after(() => m.panel.unmount());
  const timer = () => q(m, '[data-field="review-time"]');
  const accept = () => q(m, '[data-action="pair-accept"]');
  s.pairing = { open_until: now + 2000, attempts_left: 1, awaiting_decision: true,
    incoming_review: { attempt: 2, until: now + 30000 } };
  m.panel.update(s);
  asked(m, prompt({ supports_requests: true }));
  assert.ok(timer().hidden);
  t.mock.timers.tick(6000);
  s.pairing.open_until = null;
  s.pairing.incoming_review = { attempt: 3, until: Date.now() + 120000 };
  m.panel.update(s);
  assert.ok(timer().hidden);
  m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { files: true } });
  assert.equal(timer().hidden, false);
  assert.equal(timer().getAttribute("aria-live"), "off");
  assert.match(timer().textContent, /2:00/);
  const original = accept();
  t.mock.timers.tick(57000);
  assert.match(timer().textContent, /1:03/);
  assert.ok(accept() === original);
  m.panel.update({ ...s, pairing: { ...s.pairing, incoming_review: { attempt: 4, until: Date.now() + 2000 } } });
  assert.ok(timer().hidden);
  m.panel.update(s);
  t.mock.timers.tick(63000);
  assert.match(timer().textContent, /Waiting for pairing status/);
  assert.equal(cmds(m, "pairing_confirm").length, 0);
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: false, why: "expired" });
  assert.ok(timer() === null);
});

test("outgoing review time disappears on confirmation and does not apply to the next code", async t => {
  const s = localState();
  s.pairing = { awaiting_decision: true, outgoing_review: { attempt: 3, until: Date.now() + 120000 } };
  const m = await open(s);
  t.after(() => m.panel.unmount());
  const timer = () => q(m, '[data-field="review-time"]');
  asked(m, prompt({ initiator: true, supports_requests: true }));
  assert.equal(timer().hidden, false);
  approve(m);
  assert.ok(timer().hidden);
  await tick();
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: false, why: "expired" });
  asked(m, prompt({ initiator: true, supports_requests: true, attempt: 4 }));
  assert.ok(timer().hidden);
});

const saveErrorFor = (m, id) => q(m, '[data-peer="' + id + '"] [data-field="save-error"]')?.textContent ?? "";

for (const [group, section] of [["permission", "Access"], ["file", "File shortcuts"], ["option", "Connection and keyboard"]]) {
  for (const ok of [false, true]) {
    test("a late save error is separate from the pairing outcome " + group + " " + ok, async t => {
      const { m, s, saves, edit, box, apply, expire } = await unconfirmedChange(t, group);
      const seen = [], removed = [];
      m.ctx.notify = (text, opts) => { seen.push({ text, opts }); return seen.length; };
      m.ctx.dismiss_notice = id => removed.push(id);
      edit(true);
      asked(m, prompt({ name: "Visitor" }));
      if (ok) approve(m);
      else q(m, '[data-action="pair-reject"]').click();
      await tick();
      m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok,
        ...(ok ? { peer: prompt().fingerprint } : { why: "rejected" }) });
      const status = () => q(m, "[data-device-status]").textContent;
      const outcome = status();
      assert.match(outcome, ok ? /succeeded/ : /declined/);
      saves[0].reject({ message: "Could not save" });
      await tick();
      await expire();
      m.panel.update(structuredClone(s));
      assert.equal(status(), outcome);
      assert.equal(box().checked, false);
      assert.match(saveErrorFor(m, P3), new RegExp(section + ".*Could not save"));
      assert.equal(saveErrorFor(m, P2), "");
      assert.equal(seen.filter(n => n.opts?.device === P3 && /Office PC.*Could not save/.test(n.text)).length, 1);
      const id = seen.length;
      edit(true);
      assert.match(saveErrorFor(m, P3), /Could not save/);
      apply(1);
      saves[1].resolve();
      await tick();
      assert.equal(saveErrorFor(m, P3), "");
      assert.ok(removed.includes(id));
      m.panel.update(structuredClone(s));
      assert.equal(box().checked, true);
      assert.equal(saves.length, 2);
      assert.equal(cmds(m, "pairing_confirm").length, 1);
    });
  }
}

for (const order of ["reply first", "event first", "lost reply"]) {
  test("an older save cannot clear another device error " + order, async t => {
    const { m, s, saves, edit, apply, expire } = await unconfirmedChange(t);
    edit(true);
    if (order === "lost reply") {
      edit(false);
      apply(0);
      m.panel.update(structuredClone(s));
    }
    const option = () => q(m, '[data-peer="' + P2 + '"] [data-option="auto_connect"]');
    const expected = !option().checked;
    const retry = () => {
      const input = option();
      input.checked = expected;
      input.dispatch("change");
    };
    retry();
    saves[1].reject({ message: "Keyboard save failed" });
    await tick();
    const primary = () => q(m, "[data-device-status]").textContent;
    assert.equal(primary(), "Keyboard save failed");
    if (order === "lost reply") await expire();
    const n = order === "lost reply" ? 2 : 0;
    assert.equal(saves[n].args.peer, P3);
    apply(n);
    if (order === "event first") m.panel.update(structuredClone(s));
    saves[n].resolve();
    await tick();
    m.panel.update(structuredClone(s));
    assert.equal(primary(), "Keyboard save failed");
    assert.equal(saveErrorFor(m, P3), "");
    assert.match(saveErrorFor(m, P2), /Keyboard save failed/);
    retry();
    s.peers.find(p => p.id === P2).options.auto_connect = expected;
    m.panel.update(structuredClone(s));
    assert.equal(saveErrorFor(m, P2), "");
    assert.doesNotMatch(primary(), /failed/);
    saves.at(-1).resolve();
    await tick();
    assert.equal(option().checked, expected);
  });
}

test("independent setting errors survive redraws and clear only for their own group or device", async t => {
  const { m, s, saves, edit, row, apply } = await unconfirmedChange(t);
  edit(true);
  const field = row().querySelector('[data-option="auto_connect"]');
  field.checked = true;
  field.dispatch("change");
  saves[0].reject({ message: "Grant failed" });
  saves[1].reject({ message: "Options failed" });
  await tick();
  const messages = () => [...row().querySelectorAll('[data-field="save-error"]')].map(e => e.textContent).join(" ");
  assert.match(messages(), /Grant failed/);
  assert.match(messages(), /Options failed/);
  edit(true);
  apply(2);
  saves[2].resolve();
  await tick();
  assert.doesNotMatch(messages(), /Grant failed/);
  assert.match(messages(), /Options failed/);
  m.panel.update({ ...structuredClone(s), peers: [] });
  assert.doesNotMatch(q(m, "[data-device-status]").textContent, /failed/);
  m.panel.update(structuredClone(s));
  assert.equal(messages(), "");
});

test("a re-pair retires a local save error without hiding its own result", async t => {
  const { m, s, saves, edit } = await unconfirmedChange(t);
  edit(true);
  saves[0].reject({ message: "Grant failed" });
  await tick();
  assert.match(saveErrorFor(m, P3), /Grant failed/);
  asked(m, prompt({ fingerprint: P3 }));
  approve(m);
  await tick();
  m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: true, peer: P3 });
  m.panel.update(structuredClone(s));
  assert.equal(saveErrorFor(m, P3), "");
  assert.match(q(m, "[data-device-status]").textContent, /succeeded/);
});

async function removalCase(t, group = "permission") {
  const sent = [];
  const h = await unconfirmedChange(t, group, {
    peer_forget: args => new Promise((resolve, reject) => sent.push({ args, resolve, reject })),
  });
  const action = name => h.row()?.querySelector('[data-action="' + name + '"]');
  const status = () => q(h.m, '[data-device-status]').textContent;
  const remove = () => {
    action("forget").click();
    const decision = action("forget-confirm");
    decision.click();
    return decision;
  };
  return { ...h, action, remove, status, sent };
}

for (const group of ["permission", "file", "option"]) {
  test("forget failure reads the saved value even when its event was lost " + group, async t => {
    const { m, row, box, edit, apply, expire, probe, saves, sent, remove, status } = await removalCase(t, group);
    edit(true);
    saves[0].resolve();
    await tick();
    assert.ok(box().checked);
    remove();
    assert.ok(box().disabled && box().checked);
    apply(0);
    sent[0].reject({ code: "gagal_simpan", message: "Could not save: Other" });
    await tick();
    assert.equal(probe.reads, 1);
    assert.ok(!box().disabled && box().checked, "only the engine can confirm the grant");
    assert.match(status(), /could not forget.*access/i);
    assert.doesNotMatch(status(), /Other/);
    assert.match(row().querySelector('[data-field="save-error"]').textContent, /forget/i);
    await expire();
    assert.equal(probe.reads, 1);
    assert.equal(cmds(m, "peer_forget").length, 1);
    assert.equal(saves.length, 1);
  });

  test("forget holds all edits without replaying a queued change " + group, async t => {
    const { m, row, box, edit, apply, expire, probe, saves, sent, remove, action, status } = await removalCase(t, group);
    edit(true);
    edit(false);
    const old = box();
    const decision = remove();
    assert.equal(sent.length, 1);
    assert.equal(sent[0].args.peer, P3);
    assert.ok(row().querySelectorAll("input").every(input => input.disabled));
    assert.equal(action("forget").getAttribute("aria-busy"), "true");
    assert.equal(action("forget").getAttribute("aria-disabled"), "true");
    action("forget").click();
    decision.click();
    assert.ok(!action("forget-confirm"));
    old.dispatch("change");
    box().dispatch("change");
    apply(0);
    saves[0].resolve();
    await tick();
    assert.equal(saves.length, 1);
    assert.equal(cmds(m, "peer_forget").length, 1);
    assert.equal(probe.reads, 0);
    await expire();
    assert.equal(probe.reads, 1);
    assert.ok(!box().disabled && box().checked);
    assert.match(status(), /could not confirm.*access/i);
    sent[0].reject({ message: "Late error" });
    await expire();
    assert.equal(probe.reads, 1);
    assert.doesNotMatch(status(), /Late error/);
    assert.equal(saves.length, 1);
    assert.equal(sent.length, 1);
  });
}

test("forget does not announce removal on an acknowledgement alone", async t => {
  const { m, s, row, box, remove, sent, probe, expire, status } = await removalCase(t);
  remove();
  sent[0].resolve();
  await tick();
  assert.ok(box().disabled);
  assert.doesNotMatch(status(), /forgotten/i);
  s.peers.shift();
  await expire();
  assert.equal(probe.reads, 1);
  assert.ok(!row());
  assert.match(status(), /forgotten/i);
  assert.equal(cmds(m, "peer_forget").length, 1);
});

test("forget accepts a removal event without waiting for a reply and isolates the next pairing", async t => {
  const { m, s, row, box, edit, saves, remove, sent, probe, expire, status } = await removalCase(t);
  edit(true);
  remove();
  m.panel.update({ ...s, peers: s.peers.slice(1) });
  assert.ok(!row());
  assert.match(status(), /forgotten/i);
  m.panel.update(structuredClone(s));
  assert.ok(!box().disabled && !box().checked);
  const before = status();
  sent[0].reject({ message: "Stale failure" });
  saves[0].resolve();
  await expire();
  assert.equal(probe.reads, 0);
  assert.equal(status(), before);
  assert.ok(!box().disabled && !box().checked);
  assert.ok(!row().querySelector('[data-field="save-error"]'));
});

test("forget keeps unknown permissions read only through failed removal and recovers by reading only", async t => {
  const { m, row, box, edit, apply, expire, saves, probe, remove, action, sent, status } = await removalCase(t);
  probe.read = () => { throw Error("offline"); };
  edit(true);
  await expire();
  assert.ok(box().disabled && action("check-settings"));
  remove();
  sent[0].reject({ code: "gagal_simpan", message: "Could not save: Other" });
  await tick();
  assert.ok(box().disabled && action("check-settings"));
  assert.match(row().querySelector('[data-field="save-warning"]').textContent, /access/i);
  const before = probe.reads;
  apply(0);
  probe.read = null;
  action("check-settings").click();
  await tick();
  assert.equal(probe.reads, before + 1);
  assert.ok(!box().disabled && box().checked);
  assert.ok(!action("check-settings"));
  assert.match(status(), /could not forget/i);
  assert.equal(cmds(m, "peer_forget").length, 1);
  assert.equal(saves.length, 1);
});

test("forget never offers another removal on an unreadable snapshot without checking first", async t => {
  const { action, box, expire, probe, remove, sent } = await removalCase(t);
  probe.read = () => { throw Error("offline"); };
  remove();
  await expire();
  assert.ok(action("check-settings") && box().disabled);
  action("forget")?.click();
  assert.ok(!action("forget-confirm"));
  assert.equal(sent.length, 1);
  probe.read = null;
  action("check-settings").click();
  await tick();
  remove();
  assert.equal(sent.length, 2, "a fresh confirmation can retry once the computer is known to be paired");
});

test("forget drops a delayed read and its warning when unmounted", async t => {
  const { m, remove, expire, sent, probe } = await removalCase(t);
  let rejectRead;
  probe.read = () => new Promise((_, reject) => { rejectRead = reject; });
  const notices = [];
  m.ctx.notify = (...args) => notices.push(args);
  remove();
  await expire();
  assert.equal(probe.reads, 1);
  m.panel.unmount();
  rejectRead(Error("offline"));
  sent[0].reject({ message: "Stale failure" });
  await expire();
  assert.deepEqual(notices, []);
  assert.equal(probe.reads, 1);
});

test("forget keeps keyboard focus on a safe action while pending and after removal", t => withDom(async focused => {
  const { m, action, s } = await removalCase(t);
  m.panel.showDevice(P3);
  m.doc.activeElement = action("forget");
  action("forget").click();
  assert.ok(focused.at(-1) === action("forget-cancel"));
  m.doc.activeElement = action("forget-confirm");
  action("forget-confirm").click();
  assert.ok(focused.at(-1) === action("forget"));
  m.doc.activeElement = action("forget");
  m.panel.update({ ...s, peers: s.peers.slice(1) });
  assert.ok(focused.at(-1) === q(m, '[id="dev-h-peers"]'));
  assert.match(q(m, '[data-device-status]').textContent, /forgotten/i);
}));

for (const group of ["permission", "file", "option"]) {
  for (const timing of ["reply", "event", "event then reply", "read unavailable", "rejected", "removed"]) {
    test(`a delayed save cannot erase a queued undo on an old snapshot ${group} ${timing}`, async t => {
      const { m, s, saves, row, box, edit, apply, expire, probe } = await unconfirmedChange(t, group);
      const update = () => m.panel.update(structuredClone(s));
      const warning = () => row()?.querySelector('[data-field="save-warning"]') ||
        row()?.querySelector('[data-field="save-error"]');
      edit(true);
      t.mock.timers.tick(150);
      edit(false);
      t.mock.timers.tick(550);
      const other = q(m, '[data-peer="' + P2 + '"] [data-option="auto_connect"]');
      other.checked = !other.checked;
      other.dispatch("change");
      assert.equal(saves.length, 2);
      if (timing === "read unavailable") probe.read = () => { throw Error("offline"); };
      t.mock.timers.tick(4300);
      await tick();
      assert.ok(warning(), "the unchanged snapshot does not prove the undo");
      probe.read = null;
      t.mock.timers.tick(700);
      await tick();
      update();
      assert.ok(warning(), "a refresh from a different computer is not proof either");
      assert.equal(saves.length, 2);
      t.mock.timers.tick(800);

      if (timing === "removed") {
        m.panel.update({ ...s, peers: s.peers.slice(1) });
        update();
        saves[0].resolve();
        await expire();
        assert.equal(saves.length, 2);
        assert.ok(!warning() && !box().checked);
        return;
      }
      if (timing === "rejected") {
        saves[0].reject({ message: "Rejected before saving" });
        await tick();
        update();
        assert.ok(!box().checked && !box().disabled);
        assert.equal(saves.length, 2, "the saved value was already correct");
        return;
      }

      apply(0);
      if (timing.includes("event")) update();
      if (timing !== "event") saves[0].resolve();
      await tick();
      assert.equal(saves.length, 3, "send exactly the unsubmitted undo");
      const undo = saves[2].args;
      assert.equal(undo.peer, P3);
      assert.equal(group === "file" ? undo.files.accept_direct
        : group === "permission" ? undo.perms.control : undo.auto_connect, false);
      update();
      assert.equal(saves.length, 3);
      apply(2);
      saves[2].resolve();
      await tick();
      update();
      saves[0].reject({ message: "The original reply arrived late" });
      await expire();
      assert.equal(saves.length, 3);
      assert.ok(!box().checked && !box().disabled && !warning());
      assert.ok(saveErrorFor(m, P2), "the unrelated computer error remains visible");
    });
  }
}

for (const timing of ["during", "after", "replaced"]) {
  test("a late forget acknowledgement checks the pairing it belongs to " + timing, async t => {
    const { m, s, remove, sent, probe, row, expire, status } = await removalCase(t);
    let releaseRead;
    if (timing === "during") {
      const before = structuredClone(s);
      probe.read = () => new Promise(resolve => { releaseRead = () => { m.panel.update(before); resolve(); }; });
    }
    remove();
    await expire();
    assert.equal(probe.reads, 1);
    if (timing === "replaced") {
      m.panel.update({ ...s, peers: s.peers.slice(1) });
      m.panel.update(structuredClone(s));
    } else {
      s.peers.shift();
    }
    probe.read = null;
    sent[0].resolve();
    await tick();
    if (releaseRead) { releaseRead(); await tick(); }
    if (timing === "replaced") {
      assert.ok(row() && !row().querySelector('[data-field="save-error"]'));
      assert.equal(probe.reads, 1);
    } else {
      assert.ok(!row());
      assert.equal(probe.reads, 2);
      assert.doesNotMatch(status(), /could not confirm|still have access/i);
    }
    assert.equal(sent.length, 1);
  });
}

for (const [peer, op] of [[P2, "peer_connect"], [P3, "peer_disconnect"]]) {
  test("the connection status catches up after acknowledgment without a state event " + op, async t => {
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const s = localState(), m = await open(s);
    t.after(() => m.panel.unmount());
    let reads = 0;
    const after = structuredClone(s);
    const p = after.peers.find(p => p.id === peer);
    p.online = !p.online;
    p.connecting = false;
    m.ctx.state = { refresh: async () => { reads++; m.panel.update(after); } };
    const button = () => q(m, '[data-peer="' + peer + '"] [data-connection]');
    button().click();
    await tick();
    assert.equal(button().getAttribute("aria-busy"), "true");
    button().click();
    assert.equal(cmds(m, op).length, 1);
    t.mock.timers.tick(5000);
    await tick();
    assert.equal(reads, 1);
    assert.equal(button().textContent, p.online ? "Disconnect" : "Reconnect");
    assert.ok(!button().hasAttribute("aria-disabled"));
    assert.equal(q(m, '[data-device-status]').textContent, "");
    assert.equal(cmds(m, op).length, 1);
  });

  for (const timeout of [false, true]) test("a late connection problem leaves the newer pairing status visible " + op + " " + timeout, async t => {
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const s = localState(), m = await open(s);
    t.after(() => m.panel.unmount());
    const seen = [], removed = [];
    let reject;
    m.ctx.notify = (text, opts) => { seen.push({ text, opts }); return seen.length; };
    m.ctx.dismiss_notice = id => removed.push(id);
    m.ctx.state = { get: () => s, refresh: async () => m.panel.update(structuredClone(s)) };
    await remount(m, s, { ...NOOPS, [op]: () => new Promise((_, fail) => { reject = fail; }) });
    q(m, '[data-peer="' + peer + '"] [data-connection]').click();
    m.ipc.emit(PAIRING, prompt({ name: "Visitor" }));
    q(m, '[data-action="pair-reject"]').click();
    await tick();
    m.ipc.emit(PAIRING, { type: "pairing_result", attempt: 3, ok: false, why: "rejected" });
    const status = () => q(m, "[data-device-status]").textContent;
    assert.match(status(), /declined/i);
    if (timeout) t.mock.timers.tick(5001);
    else reject({ message: "Connection unavailable" });
    await tick();
    assert.match(status(), /declined/i);
    const problem = seen.findIndex(note => note.opts?.device === peer && /connection/i.test(note.text));
    assert.ok(problem >= 0);
    const p = s.peers.find(p => p.id === peer);
    p.online = !p.online;
    p.connecting = false;
    m.panel.update(structuredClone(s));
    assert.ok(removed.includes(problem + 1));
    assert.match(status(), /declined/i);
    assert.equal(cmds(m, op).length, 1);
  });
}

for (const group of ["permission", "file", "option"]) {
  for (const timing of ["during", "after", "retried", "replaced"]) {
    test(`a single late save checks its own result once ${group} ${timing}`, async t => {
      const { m, s, edit, box, saves, apply, expire, probe } = await unconfirmedChange(t, group);
      let complete;
      if (timing === "during") {
        const old = structuredClone(s);
        probe.read = () => new Promise(resolve => {
          complete = () => { m.panel.update(old); resolve(); };
        });
      }
      edit(true);
      await expire();
      assert.equal(probe.reads, 1);
      if (timing === "retried") edit(true);
      else if (timing === "replaced") {
        m.panel.update({ ...s, peers: [] });
        m.panel.update(structuredClone(s));
      } else apply(0);
      probe.read = null;
      saves[0].resolve();
      await tick();
      if (complete) { complete(); await tick(); }
      if (timing === "retried" || timing === "replaced") {
        assert.equal(probe.reads, 1);
        assert.equal(box().checked, timing === "retried");
      } else {
        assert.equal(probe.reads, 2);
        assert.ok(box().checked && !box().disabled);
        assert.equal(saveErrorFor(m, P3), "");
        await expire();
        assert.equal(probe.reads, 2);
      }
      assert.equal(saves.length, timing === "retried" ? 2 : 1);
    });
  }

  test("a queued undo cannot overwrite a different saved setting " + group, async t => {
    const { m, s, saves, edit, box, expire } = await unconfirmedChange(t, group);
    edit(true);
    edit(false);
    const p = s.peers[0];
    if (group === "permission") p.my_perms.broadcast = !p.my_perms.broadcast;
    else if (group === "option") p.options.swap_ctrl_cmd = !p.options.swap_ctrl_cmd;
    else p.options.files.allow_drop = true;
    await expire();
    saves[0].resolve();
    await tick();
    assert.equal(saves.length, 1);
    assert.ok(saveErrorFor(m, P3));
    assert.ok(!box().checked);
  });
}

for (const timing of ["before timeout", "after timeout", "failed removal", "while removing"]) {
  test("a stale read cannot restore revoked control " + timing, async t => {
    const { m, s, row, box, edit, remove, sent, action, saves, apply, expire } = await removalCase(t);
    const local = s.peers[0].my_perms;
    local.control = true;
    local.clip_read = false;
    m.panel.update(structuredClone(s));
    assert.ok(box().checked);
    edit(false);
    if (timing === "after timeout") await expire();
    if (timing === "while removing") remove();
    saves[0].resolve();
    await tick();
    if (timing === "failed removal") remove();
    if (sent.length) {
      sent[0].reject({ code: "gagal_simpan" });
      await tick();
    }
    await expire();
    const clip = () => row().querySelector('[data-perm="clip_read"]');
    assert.ok(box().disabled && clip().disabled && action("check-settings"));
    action("check-settings").click();
    await tick();
    assert.ok(box().disabled && clip().disabled, "an unchanged read is still stale");
    clip().checked = true;
    clip().dispatch("change");
    assert.equal(saves.length, 1);
    apply(0);
    action("check-settings").click();
    await tick();
    assert.ok(!action("check-settings") && !box().disabled && !box().checked);
    clip().checked = true;
    clip().dispatch("change");
    assert.equal(saves.length, 2);
    assert.equal(saves[1].args.perms.control, false);
    assert.equal(saves[1].args.perms.clip_read, true);
    assert.deepEqual(saves[1].args.before, saves[0].args.perms);
    assert.equal(cmds(m, "peer_forget").length, sent.length);
  });
}

for (const group of ["permission", "file", "option"]) {
  test("reviewed edits carry the original group through a rapid undo " + group, async t => {
    const { saves, edit } = await unconfirmedChange(t, group);
    edit(true);
    edit(false);
    saves[0].resolve();
    await tick();
    assert.equal(saves.length, 2);
    const values = ({ peer, before, perms, ...rest }) => perms ?? rest;
    assert.deepEqual(saves[1].args.before, values(saves[0].args));
    assert.deepEqual(saves[0].args.before, values(saves[1].args));
  });

  test("a conflict checks the current choice without replaying another edit " + group, async t => {
    const { s, m, saves, edit, box, row, probe } = await unconfirmedChange(t, group);
    edit(true);
    edit(false);
    saves[0].reject({ code: "settings_conflict", message: "Changed" });
    await tick();
    assert.equal(saves.length, 1);
    assert.equal(probe.reads, 1);
    assert.ok(box().disabled);
    assert.match(saveErrorFor(m, P3), /changed.*review/i);
    const p = s.peers[0];
    if (group === "permission") p.my_perms.broadcast = !p.my_perms.broadcast;
    else if (group === "file") p.options.files.allow_drop = true;
    else p.options.swap_ctrl_cmd = !p.options.swap_ctrl_cmd;
    row().querySelector('[data-action="check-settings"]').click();
    await tick();
    assert.equal(saves.length, 1);
    assert.ok(!box().disabled && !box().checked);
    assert.match(saveErrorFor(m, P3), /changed.*review/i);
  });
}

for (const readable of [true, false]) {
  test("a late removal rejection explains storage without repeating the request " + readable, async t => {
    const { row, box, remove, expire, sent, status, probe } = await removalCase(t);
    if (!readable) probe.read = () => { throw Error("Offline"); };
    remove();
    await expire();
    sent[0].reject({ code: "gagal_simpan", message: "private-path" });
    await tick();
    const detail = row().querySelector('[data-field="save-error"]').textContent;
    assert.match(detail, /could not forget.*access.*storage.*write access/i);
    assert.match(status(), /storage.*write access/i);
    assert.doesNotMatch(status(), /private-path/);
    assert.equal(!!box().disabled, !readable);
    assert.equal(sent.length, 1);
    assert.equal(probe.reads, 1);
  });
}

for (const focus of ["check-settings", "last computer"]) {
  test("late removal restores focus and announces the verified result " + focus, t => withDom(async focused => {
    const { m, s, row, remove, expire, probe, action, status, sent } = await removalCase(t);
    if (focus !== "check-settings") {
      s.peers = [s.peers[0]];
      m.panel.update(structuredClone(s));
    }
    probe.read = () => { throw Error("Offline"); };
    remove();
    await expire();
    const check = action("check-settings");
    assert.ok(check);
    m.doc.activeElement = check;
    let release;
    probe.read = () => new Promise(resolve => { release = resolve; });
    check.click();
    s.peers.shift();
    m.panel.update(structuredClone(s));
    assert.ok(!row());
    assert.ok(focused.at(-1) === q(m, '[id="dev-h-peers"]'));
    assert.match(status(), /computer forgotten/i);
    release();
    sent[0].resolve();
    await tick();
    assert.match(status(), /computer forgotten/i);
    assert.equal(probe.reads, 2);
    assert.equal(sent.length, 1);
  }));
}

for (const initiator of [false, true]) {
  for (const order of ["after check", "while waiting", "during review", "review first"]) {
    test(`repeat pairing rereads revoked access ${order} initiator=${initiator}`, async t => {
      const { m, s, edit, expire, saves, apply } = await unconfirmedChange(t);
      const original = s.peers[0].my_perms;
      original.control = true;
      original.clip_read = true;
      m.panel.update(structuredClone(s));
      edit(false);
      if (order !== "while waiting") await expire();
      asked(m, prompt({ fingerprint: P3, supports_requests: true, initiator }));
      const review = () => {
        if (!initiator) m.ipc.emit(PAIRING, {
          type: "pairing_review", attempt: 3, request: { control: true, clipboard: true },
        });
      };
      if (order !== "during review") review();
      const accept = () => q(m, '[data-action="pair-accept"]');
      const previous = accept();
      assert.ok(previous);
      if (order === "while waiting") assert.ok(previous.disabled);
      if (order === "review first") {
        apply(0);
        m.panel.update(structuredClone(s));
      }
      saves[0].resolve();
      await tick();
      apply(0);
      m.panel.update(structuredClone(s));
      if (order === "during review") review();
      await tick();
      assert.equal(flags(m, "data-dperm").control, false, "a revoked grant was preselected again");
      assert.equal(flags(m, "data-dperm").clip_read, true);
      assert.ok(!accept().disabled);
      if (previous !== accept()) previous.click();
      assert.equal(cmds(m, "pairing_confirm").length, 0);
      t.mock.timers.tick(1100);
      accept().click();
      await tick();
      const sent = cmds(m, "pairing_confirm");
      assert.equal(sent.length, 1);
      assert.deepEqual(sent[0].args.before, s.peers[0].my_perms);
      assert.equal(sent[0].args.perms.control, false);
      assert.equal(saves.length, 1);
    });
  }
}

for (const field of ["control", "files_receive", "broadcast", "clip_write"]) {
  test("an open pairing comparison refreshes changes to saved " + field, async t => {
    const s = localState();
    s.peers[0].my_perms[field] = true;
    const m = await open(s, { os: "windows" });
    t.after(() => m.panel.unmount());
    t.mock.timers.enable({ apis: ["setTimeout"] });
    asked(m, prompt({ fingerprint: P3, supports_requests: true }));
    m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { shared_pointer: true } });
    const accept = () => q(m, '[data-action="pair-accept"]');
    const old = accept();
    s.peers[0].my_perms[field] = false;
    m.panel.update(structuredClone(s));
    assert.equal(flags(m, "data-dperm")[field], false);
    assert.match(q(m, '[data-field="access-note"]').textContent, /access changed/i);
    old.click();
    accept().click();
    assert.equal(cmds(m, "pairing_confirm").length, 0);
    t.mock.timers.tick(1001);
    accept().click();
    const sent = cmds(m, "pairing_confirm");
    assert.equal(sent.length, 1);
    assert.deepEqual(sent[0].args.before, s.peers[0].my_perms);
    assert.equal(sent[0].args.perms[field], false);
  });
}

test("an open comparison keeps deliberate changes when the saved group is unchanged", async t => {
  const s = localState();
  s.peers[0].my_perms.control = true;
  const m = await open(s);
  t.after(() => m.panel.unmount());
  asked(m, prompt({ fingerprint: P3 }));
  const permission = q(m, '[data-dperm="control"]');
  permission.checked = false;
  permission.dispatch("change");
  m.panel.update(structuredClone(s));
  assert.ok(q(m, '[data-dperm="control"]') === permission);
  assert.equal(permission.checked, false);
  approve(m);
  const [{ args }] = cmds(m, "pairing_confirm");
  assert.equal(args.perms.control, false);
  assert.deepEqual(args.before, s.peers[0].my_perms);
});

test("repeat pairing retires an outdated approval even when the result event is missing", async t => {
  const s = localState();
  s.peers[0].my_perms.control = true;
  const m = await open(s);
  t.after(() => m.panel.unmount());
  await remount(m, s, { ...NOOPS, pairing_confirm: () => { throw { code: "settings_conflict" }; } });
  const request = prompt({ fingerprint: P3 });
  asked(m, request);
  const button = q(m, '[data-action="pair-accept"]');
  button.click();
  await tick();
  assert.ok(!q(m, '[data-action="pair-accept"]'));
  assert.match(q(m, "[data-device-status]").textContent, /access changed.*pair again/i);
  asked(m, request);
  button.click();
  await tick();
  assert.ok(!q(m, '[data-action="pair-accept"]'));
  assert.equal(cmds(m, "pairing_confirm").length, 1);
  asked(m, { ...request, attempt: 4 });
  assert.ok(q(m, '[data-action="pair-accept"]'));
});

test("repeat pairing never applies the request as a default if the saved peer disappears", async t => {
  const s = localState();
  s.peers[0].my_perms.control = true;
  const m = await open(s);
  t.after(() => m.panel.unmount());
  t.mock.timers.enable({ apis: ["setTimeout"] });
  asked(m, prompt({ fingerprint: P3, supports_requests: true }));
  m.panel.update({ ...s, peers: [] });
  m.ipc.emit(PAIRING, { type: "pairing_review", attempt: 3, request: { control: true, files: true } });
  assert.ok(!Object.values(flags(m, "data-dperm")).some(Boolean));
  q(m, '[data-action="pair-reject"]').click();
  assert.equal(cmds(m, "pairing_confirm").length, 1);
  assert.equal(cmds(m, "pairing_confirm")[0].args.accept, false);
});
