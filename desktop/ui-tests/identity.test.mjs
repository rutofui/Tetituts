import test from "node:test";
import assert from "node:assert/strict";
import { createDocument, mountPanel, readRawFixtures, setupFake } from "./harness.mjs";
import { deviceCode, deviceLabel } from "../ui/lib/device-label.js";
import { start } from "../ui/app.js";

const A = "a".repeat(64);
const B = "b".repeat(64);
const fk = (root, key) => root.querySelector(`[data-fk="${key}"]`);
const label = (id) => `Office PC · ID ${id.slice(0, 8)}`;
const calls = (ipc, cmd) => ipc.calls().filter((x) => x.cmd === cmd).map((x) => x.args);

function twins() {
  const raw = readRawFixtures();
  const s = raw.state;
  s.me.controller = true;
  s.os_permissions.accessibility = "granted";
  s.focus = { mode: "local" };
  s.pointer_on = null;
  s.controlled_by = null;
  s.pairing = {};
  s.transfers = [];
  s.peers = [A, B].map((id) => {
    const p = structuredClone(s.peers[0]);
    p.id = id;
    p.their_perms.control = p.their_perms.broadcast = true;
    return p;
  });
  s.roster = s.peers.map(({ id, name, receive_label }) => ({ id, name, files_receive: true, receive_label }));
  return raw;
}

test("device labels deduplicate routes and extend ambiguous ID prefixes", () => {
  const s = twins().state;
  s.peers.shift();
  s.roster.shift();
  assert.equal(deviceLabel(s, B), "Office PC");
  const id = B.slice(0, 8) + "c".repeat(56);
  s.me = { id, name: "OFFICE  Pc " };
  assert.equal(deviceLabel(s, B), "Office PC · ID bbbbbbbbbbbb");
  assert.equal(deviceLabel(s, id), "OFFICE  Pc · ID bbbbbbbbcccc");
  assert.equal(deviceCode(s, id), "bbbbbbbbcccc");
});

test("Files, clipboard and Broadcast identify the same computers by ID after reordering", async (t) => {
  const raw = twins();
  const s = raw.state;
  const { ipc, fake } = await setupFake(raw);
  ipc.useFake({ ...fake, handlers: { ...fake.handlers, broadcast_start() {}, clipboard_send() {} } });
  const doc = createDocument(["devices", "transfer", "broadcast"]);
  const shell = await start(doc);
  t.after(() => shell.stop());
  for (const id of [A, B]) {
    const peer = doc.querySelector(`[data-peer="${id}"]`);
    assert.equal(peer.querySelector('[data-field="name"]').textContent, label(id));
    assert.match(peer.querySelector('[data-action="disconnect"]').getAttribute("aria-label"), new RegExp(label(id)));
    assert.equal(peer.querySelector('[data-action="details"]').getAttribute("aria-label"), `Manage ${label(id)}`);
    assert.equal(fk(doc, `z:${id}|pick`).getAttribute("aria-label"), `Select: ${label(id)}`);
    assert.equal(fk(doc, `c|send|${id}`).textContent, `Send clipboard to ${label(id)}`);
    assert.equal(fk(doc, `b:${id}|pick`).getAttribute("aria-label"), `Select ${label(id)}`);
    assert.equal(fk(doc, `b:${id}|monitor`).getAttribute("aria-label"), `Monitor for ${label(id)}`);
  }
  const pick = fk(doc, `b:${B}|pick`);
  pick.checked = true;
  pick.dispatch("change");
  const stale = fk(doc, `c|send|${B}`);
  ipc.emit(ipc.EVENTS.state, { ...s, peers: s.peers.toReversed() });
  stale.click();
  assert.deepEqual(calls(ipc, "clipboard_send"), []);
  assert.ok(fk(doc, `b:${B}|pick`).checked);
  assert.ok(!fk(doc, `b:${A}|pick`).checked);
  fk(doc, `c|send|${B}`).click();
  doc.querySelector('[data-action="start"]').click();
  assert.deepEqual(calls(ipc, "clipboard_send"), [{ peer: B }]);
  assert.deepEqual(calls(ipc, "broadcast_start")[0].members, [{ peer: B, monitor: 0 }]);
});

test("file review retains identity on reorder and requires reselection on a route change", async (t) => {
  const m = await mountPanel("transfer", { raw: twins() });
  t.after(() => m.panel.unmount());
  const s = m.raw.state;
  s.me.controller = false;
  m.panel.update(s);
  fk(m.root, `z:${B}|pick`).click();
  m.drops[0](["/example/document.pdf"]);
  const send = fk(m.root, "send|confirm");
  m.panel.update({ ...s, peers: s.peers.toReversed() });
  assert.equal(fk(m.root, `z:${B}|pick`).getAttribute("aria-pressed"), "true");
  const relay = { ...s, peers: [s.peers[0]], roster: s.roster.toReversed() };
  for (const state of [relay, { ...s, peers: s.peers.toReversed() }, relay]) {
    m.panel.update(state);
    assert.equal(send.getAttribute("aria-disabled"), "true");
    send.click();
    assert.deepEqual(calls(m.ipc, "files_send"), []);
    fk(m.root, `z:${B}|pick`).click();
    assert.equal(send.textContent, `Send files to ${label(B)}`);
    assert.equal(fk(m.root, `z:${B}|pick`).getAttribute("aria-pressed"), "true");
    assert.equal(fk(m.root, `z:${A}|pick`).getAttribute("aria-pressed"), "false");
  }
  m.panel.update({ ...relay, roster: [] });
  send.click();
  assert.equal(send.getAttribute("aria-disabled"), "true");
  assert.deepEqual(calls(m.ipc, "files_send"), []);
  m.panel.update(s);
  assert.equal(send.getAttribute("aria-disabled"), "true", "reconnecting must not silently reselect a missing recipient");
  fk(m.root, `z:${B}|pick`).click();
  send.click();
  assert.deepEqual(calls(m.ipc, "files_send"), [{ peer: B, relayed: false, paths: ["/example/document.pdf"] }]);
});

test("a lost target with a duplicate name requires a new monitor choice on that device", async (t) => {
  const m = await mountPanel("broadcast", { raw: twins() });
  t.after(() => m.panel.unmount());
  const s = m.raw.state;
  m.panel.update(s);
  for (const id of [A, B]) {
    const pick = fk(m.root, `b:${id}|pick`);
    pick.checked = true;
    pick.dispatch("change");
  }
  const start = () => m.root.querySelector('[data-action="start"]');
  const offline = structuredClone(s);
  offline.peers[1].online = false;
  m.panel.update(offline);
  start().click();
  assert.equal(start().getAttribute("aria-disabled"), "true");
  assert.match(m.root.querySelector('[data-role="start-why"]').textContent, /bbbbbbbb/);
  m.panel.update(s);
  assert.equal(start().getAttribute("aria-disabled"), "true");
  assert.match(m.root.querySelector('[data-role="start-why"]').textContent, /bbbbbbbb reconnected/);
  assert.equal(fk(m.root, `b:${A}|monitor`).value, "0");
  const review = fk(m.root, `b:${B}|monitor`);
  assert.equal(review.value, "");
  review.dispatch("change");
  start().click();
  assert.equal(start().getAttribute("aria-disabled"), "true", "an empty placeholder is not a choice");
  review.value = "0";
  review.dispatch("change");
  assert.ok(!start().hasAttribute("aria-disabled"));
  m.panel.update({ ...s, peers: [s.peers[0]] });
  start().click();
  assert.equal(start().getAttribute("aria-disabled"), "true");
  assert.deepEqual(calls(m.ipc, "broadcast_start"), []);
});

test("shortcuts open the address or matching file permission and recover when that peer disappears", async (t) => {
  const raw = twins();
  const s = raw.state;
  for (const peer of s.peers) peer.my_perms.files_send = false;
  const { ipc } = await setupFake(raw);
  const doc = createDocument(["devices", "transfer", "connect"]);
  const create = doc.createElement;
  doc.createElement = (tag) => {
    const el = create(tag);
    el.focus = () => { doc.activeElement = el; };
    return el;
  };
  const shell = await start(doc);
  t.after(() => shell.stop());
  shell.ctx.show("connect", { manual: true });
  const host = doc.querySelector('[data-field="host"]');
  assert.ok(host.closest("details").hasAttribute("open") && doc.activeElement === host);
  shell.show("transfer");
  const manage = fk(doc, `z:${B}|perms`);
  assert.equal(manage.getAttribute("aria-label"), `Manage access for ${label(B)}`);
  manage.click();
  const permission = doc.querySelector(`[data-peer="${B}"]`).querySelector('[data-perm="files_send"]');
  assert.ok(!permission.closest("[hidden]") && doc.activeElement === permission);
  assert.equal(doc.querySelector(`[data-peer="${A}"]`).hidden, true);
  ipc.emit(ipc.EVENTS.state, { ...s, peers: [s.peers[0]] });
  assert.equal(doc.activeElement.getAttribute("id"), "dev-h-peers");
  assert.match(doc.querySelector('[class="dev-status"]').textContent, /no longer paired/);
  shell.show("transfer");
  manage.click();
  assert.equal(doc.activeElement.getAttribute("id"), "dev-h-peers");
  assert.deepEqual(calls(ipc, "peer_set_perms"), []);
});
