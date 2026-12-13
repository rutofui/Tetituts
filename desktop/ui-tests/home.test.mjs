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
  const { target, request_id } = calls("focus_set")[0].args;
  assert.deepEqual(target, { type:"peer", peer: peer.id });
  assert.ok(Number.isSafeInteger(request_id) && request_id > 0);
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
  emit({focus: {mode:"remote", peer: peer.id}, focus_request_finished:request_id});
  assert.equal(el("[data-session-return]").getAttribute("aria-disabled"), "true");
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

test("an asynchronous denial unlocks the matching request without a focus change", async t => {
  const { shell, select, peer, button, calls, ipc, emit, el } = await boot(t);
  select(peer.id).click();
  const control = button("control-peer");
  const deviceControl = () => el('[data-action="focus"]');
  const denial = () => ipc.emit(ipc.EVENTS.notice, { code:"fokus_tidak_tersedia", message:"Control denied." });
  assert.equal(await shell.ctx.controlPeer(peer.id), true);
  const first = calls("focus_set")[0].args.request_id;
  denial();
  emit({ focus_request_finished: first + 1 });
  assert.equal(control.getAttribute("aria-disabled"), "true");
  assert.equal(deviceControl().getAttribute("aria-disabled"), "true");
  emit({ focus_request_finished: first });
  assert.equal(control.hasAttribute("aria-disabled"), false);
  assert.equal(deviceControl().hasAttribute("aria-disabled"), false);
  assert.equal(el("[data-session]").hidden, true);
  assert.match(el("[data-notice]").textContent, /Control denied/);
  assert.equal(await shell.ctx.controlPeer(peer.id), true);
  const second = calls("focus_set")[1].args.request_id;
  assert.notEqual(first, second);
  denial();
  emit({ focus_request_finished: first });
  assert.equal(control.getAttribute("aria-disabled"), "true");
  emit({ focus_request_finished: second });
  assert.equal(control.hasAttribute("aria-disabled"), false);
  assert.equal(calls("focus_set").length, 2);
});

test("completion before an IPC reply cannot release a later request", async t => {
  const replies = [];
  const { shell, peer, calls, emit, el } = await boot(t, {
    focus_set: () => new Promise((resolve, reject) => replies.push({resolve, reject})),
  });
  const first = shell.ctx.controlPeer(peer.id);
  emit({focus_request_finished:calls("focus_set")[0].args.request_id});
  const second = shell.ctx.controlPeer(peer.id);
  replies[0].reject(new Error("Stale dispatch"));
  assert.equal(await first, false);
  assert.doesNotMatch(el("[data-notice]").textContent, /Stale dispatch/);
  assert.equal(shell.ctx.pendingControl().id, calls("focus_set")[1].args.request_id);
  replies[1].resolve();
  assert.equal(await second, true);
  emit({focus:{mode:"remote",peer:peer.id}});
  assert.equal(shell.ctx.pendingControl(), null);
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
  assert.doesNotMatch(el("[data-session-shortcut]").textContent, /unavailable/);
  assert.doesNotMatch(el("[data-notice]").textContent, /Shortcut unavailable/);
});

test("global shortcut failures expire with the incoming session, chord or successful retry", async t => {
  const { shell, s, emit, ipc, el, peer } = await boot(t);
  const incoming = { controlled_by: { peer: peer.id } };
  const fail = () => ipc.emit(ipc.EVENTS.notice, {code:"shortcut_failed", message:"Shortcut unavailable"});
  const hint = () => el("[data-session-shortcut]").textContent;
  emit(incoming);
  const chord = hint();
  assert.ok(chord);
  fail();
  assert.match(hint(), /unavailable/);
  ipc.emit(ipc.EVENTS.notice, {code:"shortcut_restored"});
  assert.equal(hint(), chord);
  assert.equal(el("[data-notice]").textContent, "");
  fail();
  emit({ ...incoming, settings: { ...s.settings, chord: { ...s.settings.chord, key: "KeyT" } } });
  assert.match(hint(), /T$/);
  emit(incoming);
  assert.equal(hint(), chord);
  fail();
  emit({controlled_by:{peer:s.peers[1].id}});
  assert.equal(hint(), chord);
  fail();
  shell.ctx.notify("An unrelated notification");
  emit({});
  emit({ focus:{mode:"remote", peer:peer.id} });
  fail(); // Late global registration failure, no longer receiving input.
  assert.equal(hint(), chord);
  assert.equal(el("[data-notice]").textContent, "An unrelated notification");
  emit({focus:{mode:"broadcast", members:[peer.id]}});
  assert.equal(hint(), chord);
  emit(incoming);
  assert.equal(hint(), chord);
});
