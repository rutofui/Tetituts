import test from "node:test";
import assert from "node:assert/strict";
import { createDocument, readRawFixtures, setupFake } from "./harness.mjs";
import { start } from "../ui/app.js";
import { controlReason, crossing } from "../ui/lib/control.js";

async function boot(t, extra = {}) {
  const raw = readRawFixtures();
  const s = raw.state;
  Object.assign(s, { transfers: [], focus: {mode: "local"}, controlled_by: null, pointer_on: null });
  s.peers[0].their_perms.control = true;
  s.os_permissions.listen_events = "granted";
  const { ipc, fake } = await setupFake(raw);
  ipc.useFake({ ...fake, handlers: { ...fake.handlers, focus_set() {}, clipboard_pause() {}, ...(typeof extra === "function" ? extra(s) : extra) } });
  const doc = createDocument();
  const shell = await start(doc);
  t.after(() => shell.stop());
  const el = q => doc.querySelector(q);
  const home = el('[data-panel="home"]');
  const button = a => home.querySelector(`[data-action="${a}"]`);
  const select = id => home.querySelector(`[data-select="${id}"]`);
  const calls = cmd => ipc.calls().filter(c => c.cmd === cmd);
  const emit = changes => ipc.emit(ipc.EVENTS.state, { ...s, ...changes });
  return { shell, doc, s, ipc, el, home, select, button, emit, calls, peer: s.peers[0] };
}

test("Home and Devices share Workspace, with nested shortcuts back to the task", async t => {
  const { shell, doc, el, home, emit, button } = await boot(t);
  assert.deepEqual(doc.querySelectorAll("[data-nav]").map(n => n.textContent), ["Workspace", "Sharing", "Broadcast", "Settings"]);
  assert.ok(!home.hidden);
  emit({ peers: [] });
  assert.equal(button("add-first").closest("[hidden]"), null);
  button("add-first").click();
  assert.ok(!el('[data-panel="devices"]').hidden);
  assert.equal(el('[data-view="devices"]').getAttribute("aria-current"), "page");
  assert.equal(el('[data-nav="home"]').getAttribute("aria-current"), "page");
  shell.ctx.show("connect", { manual: true });
  assert.equal(el('[data-nav="settings"]').getAttribute("aria-current"), "page");
  assert.equal(el('[data-field="host"]').closest("details").hasAttribute("open"), true);
  el("[data-back]").click();
  assert.ok(!el('[data-panel="devices"]').hidden);
  el("[data-back]").click();
  assert.ok(!home.hidden && el("[data-back]").hidden);
});

test("Selecting a monitor never routes input. Only confirmed state moves the ring", async t => {
  const { peer, s, home, el, button, select, calls, emit } = await boot(t);
  const screen = home.querySelector(`[data-station="${peer.id}"]`);
  screen.click();
  assert.equal(select(peer.id).getAttribute("aria-pressed"), "true");
  assert.equal(select(s.me.id).getAttribute("data-receiving"), "true");
  assert.equal(screen.getAttribute("data-receiving"), "false");
  assert.equal(calls("focus_set").length, 0);
  assert.equal(button("control-peer").textContent, "Control Office PC");
  button("control-peer").click();
  await Promise.resolve();
  emit({ clipboard: { paused: true } });
  assert.equal(screen, home.querySelector(`[data-station="${peer.id}"]`));
  button("control-peer").click();
  assert.equal(calls("focus_set").length, 1);
  assert.deepEqual(calls("focus_set")[0].args, { target: {type:"peer", peer: peer.id} });
  assert.equal(screen.getAttribute("data-receiving"), "false");
  emit({focus: {mode: "remote", peer: peer.id}});
  assert.equal(screen.getAttribute("data-receiving"), "true");
  assert.ok(button("control-peer").hidden);
  assert.equal(el("[data-session-return]").textContent, "Return to this computer");
  select(s.me.id).click();
  assert.equal(screen.getAttribute("data-receiving"), "true");
  assert.equal(select(s.me.id).getAttribute("data-local-device"), "true");
  el("[data-session-return]").click();
  el("[data-session-return]").click();
  assert.equal(calls("focus_set").length, 2);
  emit({ focus:{mode:"local"} });
  assert.equal(screen.getAttribute("data-receiving"), "false");
});

test("Incoming, shared and Broadcast sessions never offer a conflicting direct switch", async t => {
  const { shell, peer, s, emit, select, el, button, calls } = await boot(t);
  shell.ctx.os = "macos";
  select(peer.id).click();
  emit({focus:null});
  assert.ok(button("control-peer").hidden);
  assert.equal(await shell.ctx.controlPeer(peer.id), false);
  assert.equal(calls("focus_set").length, 0);
  emit({controlled_by: {peer:peer.id}});
  assert.ok(button("control-peer").hidden);
  assert.equal(select(s.me.id).getAttribute("data-receiving"), "true");
  assert.equal(el("[data-session-return]").textContent, "Take back control");
  emit({settings: {...s.settings, shared_pointer:true}});
  assert.equal(select(s.me.id).getAttribute("data-receiving"), "false");
  assert.ok(!el("[data-check-session]").hidden);
  assert.ok(button("control-peer").hidden);
  emit({pointer_on:peer.id});
  assert.equal(select(peer.id).getAttribute("data-receiving"), "true");
  assert.equal(el("[data-session-return]").textContent, "Bring pointer here");
  emit({focus:{mode:"broadcast", members:[{peer:peer.id}], broadcast_mode:"keyboard"}});
  assert.ok(button("control-peer").hidden);
  assert.match(select(peer.id).querySelector("span").textContent, /Keyboard/);
  assert.equal(el("[data-session-return]").textContent, "Stop Broadcast");
});

test("A rejected switch leaves control here. An overdue reply cannot override a newer session", async t => {
  let reject;
  const { shell, el, emit, peer, s } = await boot(t, {focus_set: () => new Promise((_, fail) => { reject = fail; })});
  const first = shell.ctx.controlPeer(peer.id);
  reject(new Error("Session refused"));
  assert.equal(await first, false);
  assert.match(el("[data-notice]").textContent, /Session refused/);
  assert.equal(el("[data-session]").hidden, true);
  const next = shell.ctx.controlPeer(peer.id);
  emit({controlled_by: {peer:s.peers[1].id}});
  reject(new Error("stale failure"));
  assert.equal(await next, false);
  assert.equal(el("[data-session-return]").textContent, "Take back control");
  assert.doesNotMatch(el("[data-notice]").textContent, /stale failure/);
});

test("Manual control and a valid direct edge are independent", async t => {
  const { peer, s, button, emit, select, calls } = await boot(t);
  assert.match(crossing(s, peer.id), /right edge of Display 1, about 48% from the top/);
  s.layout.routes = [];
  assert.equal(crossing(s, peer.id), "");
  assert.equal(controlReason(s, peer), "");
  select(peer.id).click();
  const noPlace = { ...s.layout, doc: { ...s.layout.doc, devices: [s.layout.doc.devices[0]] } };
  emit({ layout: noPlace });
  assert.ok(button("control-peer").hidden);
  assert.equal(button("fix-control").textContent, "Arrange displays");
  button("fix-control").click();
  assert.equal(calls("focus_set").length, 0);
  assert.equal(calls("layout_apply").length, 0);
  assert.match(controlReason(s, {...peer, pending_pair:true}), /pairing/);
  assert.match(controlReason(s, {...peer, caps:["clip_text"]}), /cannot receive input/);
  assert.match(controlReason({...s, os_permissions:{listen_events:"denied"}}, peer, "macos"), /Input Monitoring/);
});

test("Home shows sharing scope and never invents receipt or silently sends files", async t => {
  const { s, el, button, emit, calls } = await boot(t);
  assert.match(el("[data-home-clipboard]").textContent, /Allowed to receive text · Office PC/);
  button("toggle-clipboard").click();
  assert.deepEqual(calls("clipboard_pause").at(-1).args, {on:true});
  await new Promise(resolve => setTimeout(resolve, 0));
  assert.equal(button("toggle-clipboard").disabled, true);
  assert.match(el("[data-home-clipboard]").textContent, /Waiting/);
  button("toggle-clipboard").click();
  assert.equal(calls("clipboard_pause").length, 1);
  assert.equal(button("toggle-clipboard").getAttribute("aria-checked"), "true");
  emit({ clipboard: {...s.clipboard, paused:true} });
  assert.equal(button("toggle-clipboard").disabled, false);
  assert.equal(button("toggle-clipboard").getAttribute("aria-checked"), "false");
  assert.match(el("[data-home-clipboard]").textContent, /paused/);
  button("choose-files").click();
  assert.ok(!el('[data-panel="transfer"]').hidden);
  assert.equal(calls("files_send").length, 0);
});

test("A shortcut conflict survives unrelated state updates and a status recheck respects newer events", async t => {
  let done, initial = true;
  const { shell, s, emit, ipc, el, peer } = await boot(t, snapshot => ({
    app_state() {
      if (initial) { initial = false; return snapshot; }
      return new Promise(resolve => { done = resolve; });
    },
  }));
  emit({controlled_by: {peer:peer.id}});
  ipc.emit(ipc.EVENTS.notice, {code:"shortcut_failed", message:"Shortcut unavailable"});
  emit({controlled_by: {peer:peer.id}, clipboard:{paused:true}});
  assert.match(el("[data-session-shortcut]").textContent, /unavailable/);
  const refresh = shell.ctx.recheck();
  ipc.emit(ipc.EVENTS.state, {...s, pointer_on:peer.id});
  done(s);
  await refresh;
  assert.equal(el("[data-session-return]").textContent, "Bring pointer here");
});
