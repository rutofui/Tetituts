import test from "node:test";
import assert from "node:assert/strict";
import { createDocument, readRawFixtures, setupFake } from "./harness.mjs";
import { start } from "../ui/app.js";
import { controlReason, crossing } from "../ui/lib/control.js";

async function boot(t, extra = {}) {
  const raw = readRawFixtures();
  const s = raw.state;
  Object.assign(s, { transfers: [], focus: {mode: "local"}, controlled_by: null, pointer_on: null, pairing: {} });
  s.peers[0].their_perms.control = true;
  s.peers[0].caps.push("clip_mesh");
  s.os_permissions.listen_events = "granted";
  s.os_permissions.accessibility = "granted";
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

test("First use separates finding and receiving a request, with manual addresses under more options", async t => {
  const { home, button, emit, calls, el } = await boot(t);
  assert.ok(button("pairing-open").closest("[hidden]"));
  emit({ peers: [], pairing: {} });
  assert.equal(button("add-first").textContent, "Find nearby computers");
  assert.equal(button("pairing-open").closest("[hidden]"), null);
  assert.match(button("pairing-open").textContent, /60 seconds/);
  assert.ok(button("pairing-close").hidden);
  assert.equal(calls("pairing_open").length, 0);
  const manual = button("manual-first");
  const options = manual.closest("details");
  assert.ok(options && !options.hasAttribute("open"));
  assert.ok(options.contains(button("network-first")));
  options.setAttribute("open", "");
  manual.click();
  assert.ok(home.hidden);
  assert.ok(el('[data-field="host"]').closest("details").hasAttribute("open"));
  assert.equal(calls("pair_with").length, 0);
});

test("Home waits for the pairing window state and shares in-flight opens and closes with Devices", async t => {
  const { shell, s, doc, home, button, emit, calls, el } = await boot(t, { pairing_open() {}, pairing_close() {} });
  const update = open_until => emit({ peers: [], pairing: { open_until } });
  update(null);
  const allow = button("pairing-open"), close = button("pairing-close");
  const devices = el('[data-panel="devices"]');
  allow.focus = () => { doc.activeElement = allow; };
  close.focus = () => { doc.activeElement = close; };
  allow.focus();
  allow.click();
  allow.click();
  update(null);
  assert.equal(allow.getAttribute("aria-disabled"), "true");
  assert.ok(close.hidden);
  const other = devices.querySelector('[data-action="pairing-open"]');
  assert.equal(other.getAttribute("aria-disabled"), "true");
  other.click();
  assert.equal(calls("pairing_open").length, 1);
  update(Date.now() + 60_000);
  assert.ok(allow.hidden && button("add-first").hidden && button("pairing-active").hidden);
  assert.ok(!close.hidden && !close.hasAttribute("aria-disabled"));
  assert.equal(doc.activeElement, close);
  assert.ok(home.querySelector('[role="status"]').textContent.includes(s.me.name));
  assert.match(home.querySelector('[role="timer"]').textContent, /\d+ s left/);
  let prevented = false;
  close.dispatch("keydown", { key: "Enter", repeat: true, preventDefault() { prevented = true; } });
  assert.ok(prevented);
  assert.equal(calls("pairing_close").length, 0);
  close.click();
  close.click();
  assert.equal(calls("pairing_close").length, 1);
  update(null);
  assert.equal(doc.activeElement, allow);
  assert.ok(!allow.hidden && close.hidden && !allow.hasAttribute("aria-disabled"));
  assert.equal(calls("pairing_confirm").length, 0);
  emit({ pairing: { open_until: Date.now() + 60_000 } });
  assert.ok(!button("pairing-active").hidden && allow.closest("[hidden]"));
  button("pairing-active").click();
  assert.ok(!devices.hidden);
  shell.ctx.back();
  update(null);
});

test("The Home guide's Devices route works with existing peers and when both windows are open", async t => {
  const { s, home, emit, button, el, calls } = await boot(t);
  const devices = el('[data-view="devices"]');
  const add = el('[data-action="add-device"]');
  const pair = () => el('[data-panel="devices"]').querySelector('[data-action="pair"]');
  assert.ok(button("add-first").closest("[hidden]"));
  devices.click();
  assert.ok(pair().closest("[hidden]"));
  assert.equal(add.textContent, "Add device");
  add.click();
  assert.equal(pair().closest("[hidden]"), null);
  add.click();

  el('[data-view="home"]').click();
  emit({ peers: [], pairing: { open_until: Date.now() + 60_000 } });
  const guide = home.querySelector('[role="status"]').textContent;
  assert.match(guide, /Find nearby computers or open Devices.*Add device if shown.*Pair next to/);
  assert.ok(guide.includes(s.me.name));
  assert.ok(button("add-first").hidden);
  devices.click();
  assert.ok(add.hidden);
  assert.equal(pair().closest("[hidden]"), null);
  assert.ok(!pair().disabled);
  assert.equal(calls("pairing_close").length + calls("pair_with").length, 0);
});

test("A failed first pairing window can be retried, and expiration never reopens it", async t => {
  let failures = 1;
  const { el, home, button, calls, emit } = await boot(t, {
    pairing_open() { if (failures-- > 0) throw new Error("Cannot receive requests yet"); },
  });
  t.mock.timers.enable({ apis: ["Date", "setInterval"], now: Date.now() });
  emit({ peers: [], pairing: {} });
  const allow = button("pairing-open");
  allow.click();
  await new Promise(resolve => setImmediate(resolve));
  assert.match(el("[data-notice]").textContent, /Cannot receive requests yet/);
  assert.ok(!allow.hidden && !allow.hasAttribute("aria-disabled"));
  allow.click();
  assert.equal(el("[data-notice]").textContent, "");
  emit({ peers: [], pairing: { open_until: Date.now() + 2000 } });
  t.mock.timers.tick(1000);
  assert.equal(home.querySelector('[role="timer"]').textContent, "1 s left");
  t.mock.timers.tick(1000);
  assert.ok(!allow.hidden && button("pairing-close").hidden);
  assert.match(home.querySelector('[role="status"]').textContent, /expired/);
  assert.equal(calls("pairing_open").length, 2);
  assert.equal(calls("pairing_close").length, 0);
});

test("An unavailable listener blocks incoming pairing and links directly to its setting", async t => {
  const { doc, s, button, home, emit, el, calls } = await boot(t);
  emit({ peers: [], pairing: {}, me: { ...s.me, listening: false } });
  const allow = button("pairing-open");
  assert.ok(allow.disabled && !button("add-first").disabled);
  assert.match(home.querySelector('[role="status"]').textContent, /Accept incoming connections/);
  allow.click();
  assert.equal(calls("pairing_open").length, 0);
  const setting = el('[data-field="listening"]');
  setting.focus = () => { doc.activeElement = setting; };
  button("pairing-settings").click();
  assert.equal(doc.activeElement, setting);
  assert.ok(!el('[data-panel="settings"]').hidden);
  assert.equal(calls("set_listening").length, 0);
  emit({ peers: [], pairing: {} });
  assert.ok(!allow.disabled && button("pairing-settings").hidden);
});

test("an active code review outlives admission without offering to open a new window", async t => {
  const { home, button, calls, emit, el } = await boot(t);
  const incoming = { peers: [], pairing: { open_until: null, closed_reason: "expired", awaiting_decision: true } };
  emit(incoming);
  assert.match(home.querySelector('[role="status"]').textContent, /pairing code/i);
  assert.ok(button("pairing-open").hidden && button("pairing-close").hidden);
  assert.ok(!el('[id="dev-h-win"]').closest("section").querySelector('[data-action="pairing-open"]'));
  button("pairing-open").click();
  assert.equal(calls("pairing_open").length, 0);
  emit({ peers: [], pairing: { ...incoming.pairing, awaiting_decision: false } });
  assert.ok(!button("pairing-open").hidden);
});

test("Workspace and Arrange displays agree on saved computers, with no routing to an unknown device", async t => {
  const { s, el, emit, home, select, button, calls } = await boot(t);
  const layout = structuredClone(s.layout);
  const unknown = "f".repeat(64);
  const old = { ...structuredClone(layout.doc.devices[0]), device: unknown, x: -2000 };
  old.monitors[0].id = "uuid-of-an-unknown-monitor";
  layout.doc.devices.push(old);
  emit({ layout });
  assert.equal(home.querySelectorAll("[data-station]").length, el('[data-panel="layout"]').querySelectorAll("[data-monitor]").length);
  const key = select(unknown);
  assert.equal(key.querySelector("span").textContent, "Not detected");
  assert.equal(key.querySelector("strong").textContent, "5 · Saved computer");
  assert.equal(el(`[data-legend-device="${unknown}"]`).querySelector("strong").textContent, key.querySelector("strong").textContent);
  assert.equal(el(`[data-station="${unknown}"]`).getAttribute("data-receiving"), "false");
  key.click();
  assert.ok(button("control-peer").hidden);
  assert.equal(button("device-details").textContent, "Arrange displays");
  button("place-displays").click();
  assert.equal(el(`[data-device="${unknown}"]`).getAttribute("aria-pressed"), "true");
  assert.equal(calls("focus_set").length + calls("layout_apply").length, 0);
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

test("Pointer and keyboard previews link every display to its computer without selecting or routing", async t => {
  const { peer, s, home, select, calls } = await boot(t);
  const pc = select(peer.id);
  const screens = home.querySelectorAll(`[data-station="${peer.id}"]`);
  const local = select(s.me.id);
  const previewed = el => el.hasAttribute("data-preview");
  assert.equal(screens.length, 2);
  screens[1].dispatch("pointerenter", { pointerType: "mouse" });
  assert.ok(previewed(pc) && screens.every(previewed));
  assert.ok(!previewed(local));
  screens[1].dispatch("pointerleave");
  assert.equal(home.querySelector("[data-preview]"), null);
  pc.dispatch("pointerenter");
  assert.ok(screens.every(previewed));
  pc.dispatch("pointercancel");
  assert.equal(home.querySelector("[data-preview]"), null);
  pc.dispatch("pointerenter", { pointerType: "touch" });
  assert.equal(home.querySelector("[data-preview]"), null);
  pc.dispatch("focus");
  assert.ok(screens.every(previewed));
  local.dispatch("pointerenter");
  assert.ok(previewed(local) && !previewed(pc));
  local.dispatch("pointerleave");
  assert.ok(screens.every(previewed));
  pc.dispatch("blur");
  assert.equal(home.querySelector("[data-preview]"), null);
  assert.equal(local.getAttribute("data-receiving"), "true");
  assert.equal(pc.getAttribute("aria-expanded"), "false");
  assert.equal(calls("focus_set").length, 0);
});

test("Keyboard navigation previews devices. Plain Escape closes only the active details and restores focus", async t => {
  const { peer, s, doc, home, select, button, calls, emit } = await boot(t);
  const work = home.querySelector('[class="home-work"]');
  const details = home.querySelector('[id="home-details"]');
  const keys = home.querySelectorAll("[data-select]");
  const visits = [];
  for (const key of keys) key.focus = () => { visits.push(key); doc.activeElement = key; };
  function press(target, key, extra = {}) {
    let handled = false;
    const event = { target, key, preventDefault() { handled = true; }, ...extra };
    target.dispatch("keydown", event);
    if (!handled) work.dispatch("keydown", event);
    return handled;
  }
  const local = select(s.me.id), pc = select(peer.id);
  assert.ok(press(local, "ArrowRight"));
  assert.equal(doc.activeElement, pc);
  assert.ok(press(pc, "End"));
  assert.equal(doc.activeElement, keys.at(-1));
  assert.ok(press(keys.at(-1), "Home"));
  assert.equal(doc.activeElement, local);
  assert.ok(press(local, "ArrowUp"));
  assert.equal(doc.activeElement, keys.at(-1));
  assert.ok(details.hidden);
  pc.click();
  assert.equal(pc.getAttribute("aria-controls"), details.getAttribute("id"));
  assert.equal(pc.getAttribute("aria-expanded"), "true");
  const action = button("device-details");
  for (const options of [{ ctrlKey: true, altKey: true, shiftKey: true }, { isComposing: true }, { defaultPrevented: true }]) {
    assert.equal(press(action, "Escape", options), false);
  }
  assert.equal(press(button("choose-files"), "Escape"), false);
  assert.ok(!details.hidden);
  visits.length = 0;
  doc.activeElement = action;
  assert.equal(press(action, "Escape"), true);
  assert.ok(details.hidden);
  assert.equal(visits.length, 1);
  assert.equal(doc.activeElement, pc);
  assert.equal(press(pc, "Escape"), false);
  assert.equal(pc.getAttribute("aria-expanded"), "false");
  assert.equal(calls("focus_set").length, 0);
  emit({ layout: { ...s.layout, routes: [] } });
  assert.notEqual(pc, select(peer.id));
  assert.equal(press(pc, "ArrowRight"), false);
  const rebuilt = select(peer.id);
  emit({ peers: [] });
  assert.equal(press(rebuilt, "ArrowRight"), false);
});

test("Connection labels follow live transport, ignore stale routes and preserve selection", async t => {
  const { peer, s, emit, home, select, button } = await boot(t);
  const pc = select(peer.id);
  const screen = home.querySelector(`[data-station="${peer.id}"]`);
  const status = pc.querySelector("span");
  pc.click();
  assert.equal(status.textContent, "Connected · LAN");
  const update = changes => emit({ peers: [{ ...peer, ...changes }, s.peers[1]] });
  update({ online: false });
  assert.equal(status.textContent, "Offline");
  assert.equal(screen.getAttribute("data-live"), "false");
  assert.ok(button("control-peer").hidden);
  update({ online: false, connecting: true });
  assert.equal(status.textContent, "Connecting…");
  update({ pending_pair: true });
  assert.equal(status.textContent, "Pairing…");
  update({ route: { kind: "tailscale" } });
  assert.equal(status.textContent, "Connected · Tailscale");
  assert.equal(screen.getAttribute("data-live"), "true");
  assert.equal(pc.getAttribute("aria-expanded"), "true");
  assert.equal(pc, select(peer.id));
  update({ route: null });
  assert.equal(status.textContent, "Connected");
});

test("Losing the last paired device while inspecting brings focus to Find nearby computers", async t => {
  const { doc, peer, emit, select, button } = await boot(t);
  select(peer.id).click();
  const add = button("add-first");
  add.focus = () => { doc.activeElement = add; };
  doc.activeElement = button("device-details");
  emit({ peers: [] });
  assert.equal(doc.activeElement, add);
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

test("Home shows the active crossing and its reverse without offering shared pointer a direct switch", async t => {
  const { shell, peer, s, emit, home, select, button, calls } = await boot(t);
  shell.ctx.os = "windows";
  const detail = () => home.querySelector('[id="home-details"]').querySelector("p").textContent;
  const edges = () => home.querySelectorAll("[data-edge]").filter(e => !e.hidden).map(e => e.getAttribute("data-edge"));
  select(peer.id).click();
  assert.deepEqual(edges(), ["right"]);
  emit({focus: { mode:"remote", peer:peer.id }});
  assert.deepEqual(edges(), ["left"]);
  assert.match(detail(), /left edge of Display 2/);
  const shared = { settings:{ ...s.settings, shared_pointer:true }, me:{ ...s.me, controller:false }, pointer_on:s.me.id };
  emit(shared);
  assert.deepEqual(edges(), []);
  assert.match(detail(), /Shared pointer/i);
  peer.caps.push("shared_pointer");
  emit({ ...shared, pointer_on:null });
  assert.deepEqual(edges(), []);
  assert.match(detail(), /Move a mouse.*starting screen/);
  emit({ ...shared, pointer_on:null, backends:{ session:"windows", caps:["control_target"] } });
  assert.match(detail(), /input.*this computer/i);
  assert.doesNotMatch(detail(), /Move a mouse/);
  emit(shared);
  assert.deepEqual(edges(), ["right"]);
  assert.match(detail(), /right edge of Display 1/);
  assert.ok(button("control-peer").hidden);
  emit({ ...shared, pointer_on:peer.id });
  assert.deepEqual(edges(), ["left"]);
  assert.match(detail(), /left edge of Display 2/);
  emit({ ...shared, session_blocked:true });
  assert.deepEqual(edges(), []);
  assert.doesNotMatch(detail(), /edge/);
  emit({ ...shared, shared_controllers:[{device:peer.id}] });
  assert.deepEqual(edges(), []);
  assert.match(detail(), /Receiving input/);
  peer.my_perms.control = false;
  emit(shared);
  assert.deepEqual(edges(), []);
  assert.match(detail(), /both directions/);
  assert.equal(calls("focus_set").length, 0);
});

test("Wayland guides a local user across a real edge instead of requesting a switch without capture", async t => {
  const { shell, peer, s, emit, home, select, button, calls } = await boot(t);
  shell.ctx.os = "linux";
  const backends = { session:"wayland", wayland:true, caps:["control_source"] };
  const detail = () => home.querySelector('[id="home-details"]').querySelector("p").textContent;
  select(peer.id).click();
  emit({ backends });
  assert.match(detail(), /right edge of Display 1/);
  assert.ok(button("control-peer").hidden);
  assert.ok(home.querySelectorAll("[data-edge]").some(e => !e.hidden));
  assert.equal(await shell.ctx.controlPeer(peer.id), false);
  emit({ backends, layout:{ ...s.layout, routes:[] } });
  assert.match(detail(), /Arrange displays/);
  assert.doesNotMatch(detail(), /Control button/);
  assert.ok(!button("fix-control").hidden);
  emit({ backends:{ ...backends, caps:["control_target"] } });
  assert.match(detail(), /Wayland.*capture/i);
  assert.ok(home.querySelectorAll("[data-edge]").every(e => e.hidden));
  emit({ backends, focus:{ mode:"remote", peer:peer.id } });
  assert.match(detail(), /left edge of Display 2/);
  emit({ backends:{ session:"x11", caps:["control_source"] } });
  assert.ok(!button("control-peer").hidden);
  assert.equal(calls("focus_set").length, 0);
});

test("taking back shared control completes when the last controller leaves without moving the pointer", async t => {
  const { shell, peer, s, emit, select, el, button, calls } = await boot(t, { take_over() {} });
  select(peer.id).click();
  const receive = ids => emit({ shared_controllers: ids.map(device => ({ device })) });
  receive([peer.id, s.peers[1].id]);
  assert.ok(button("control-peer").hidden);
  assert.equal(await shell.ctx.controlPeer(peer.id), false);
  const action = el("[data-session-return]");
  action.click();
  receive([peer.id]);
  action.click();
  assert.equal(calls("take_over").length, 1);
  receive([]);
  assert.equal(shell.ctx.pendingControl(), null);
  assert.ok(el("[data-session]").hidden);
  assert.equal(await shell.ctx.controlPeer(peer.id), true);
});

test("a locked desktop cancels pending UI actions and cannot request a switch before unlock", async t => {
  const { shell, peer, emit, select, el, button, calls } = await boot(t);
  select(peer.id).click();
  button("control-peer").click();
  emit({ session_blocked: true });
  assert.equal(shell.ctx.pendingControl(), null);
  assert.ok(button("control-peer").hidden);
  assert.ok(!el('[data-panel="devices"]').querySelector('[data-action="focus"]'));
  assert.equal(await shell.ctx.controlPeer(peer.id), false);
  assert.equal(calls("focus_set").length, 1);
  emit({ session_blocked: false });
  assert.ok(!button("control-peer").hidden);
  assert.equal(calls("focus_set").length, 1);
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
  assert.match(crossing(s, peer.id), /right edge of Display 1, near the middle/);
  assert.match(crossing(s, s.me.id, peer.id), /left edge of Display 2/);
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
  assert.equal(el("[data-home-clipboard]").textContent, "Both ways · MacBook Ahmad ↔ Office PC");
  button("toggle-clipboard").click();
  assert.deepEqual(calls("clipboard_pause").at(-1).args, {on:true});
  await new Promise(resolve => setTimeout(resolve, 0));
  assert.equal(button("toggle-clipboard").disabled, false);
  assert.equal(button("toggle-clipboard").getAttribute("aria-disabled"), "true");
  assert.equal(button("toggle-clipboard").getAttribute("aria-busy"), "true");
  assert.match(el("[data-home-clipboard]").textContent, /Waiting/);
  button("toggle-clipboard").click();
  assert.equal(calls("clipboard_pause").length, 1);
  assert.equal(button("toggle-clipboard").getAttribute("aria-checked"), "true");
  emit({ clipboard: {...s.clipboard, paused:true} });
  assert.equal(button("toggle-clipboard").disabled, false);
  assert.equal(button("toggle-clipboard").hasAttribute("aria-disabled"), false);
  assert.equal(button("toggle-clipboard").hasAttribute("aria-busy"), false);
  assert.equal(button("toggle-clipboard").getAttribute("aria-checked"), "false");
  assert.match(el("[data-home-clipboard]").textContent, /paused/);
  button("choose-files").click();
  assert.ok(!el('[data-panel="transfer"]').hidden);
  assert.equal(calls("files_send").length, 0);
});

test("Clipboard sync distinguishes its switch from send and receive access", async t => {
  const { peer, s, el, doc, button, emit, calls } = await boot(t);
  const clip = button("toggle-clipboard");
  const status = el("[data-clip-switch-state]");
  const scope = el("[data-home-clipboard]");
  const review = button("review-clipboard");
  assert.equal(clip.getAttribute("aria-describedby"), scope.getAttribute("id"));
  assert.ok(review.hidden);
  const recipient = { ...peer, my_perms: { ...peer.my_perms, clip_read: false } };
  emit({ peers: [recipient] });
  assert.equal(status.textContent, "On");
  assert.equal(clip.getAttribute("aria-checked"), "true");
  assert.equal(scope.textContent, "Receive only · MacBook Ahmad ← Office PC");
  assert.ok(!review.hidden);
  recipient.my_perms.clip_write = false;
  emit({ peers: [recipient] });
  assert.equal(scope.textContent, "No text access. Review permissions on both computers.");
  assert.equal(status.textContent, "Idle");

  const title = el("[data-clipboard-title]");
  const transfer = el('[data-panel="transfer"]');
  assert.ok(transfer.contains(title));
  title.focus = () => { doc.activeElement = title; };
  let position;
  title.scrollIntoView = options => { position = options.block; };
  doc.activeElement = review;
  review.click();
  assert.equal(transfer.hidden, false);
  assert.equal(doc.activeElement, title);
  assert.equal(position, "start");
  el("[data-back]").click();
  assert.ok(!el('[data-panel="home"]').hidden);
  assert.equal(calls("clipboard_pause").length, 0);
  assert.equal(calls("clipboard_send").length, 0);

  doc.activeElement = review;
  clip.focus = () => { doc.activeElement = clip; };
  emit({ peers: [peer] });
  assert.equal(doc.activeElement, clip);
  assert.ok(review.hidden);
  assert.match(scope.textContent, /Office PC/);
  emit({ peers: [recipient], clipboard: { ...s.clipboard, paused: true } });
  assert.equal(status.textContent, "Paused");
  assert.equal(clip.getAttribute("aria-checked"), "false");
  assert.ok(review.hidden);
  for (const changes of [{ online: false }, { pending_pair: true }, { caps: ["clip_files"] }]) {
    emit({ peers: [{ ...recipient, ...changes }] });
    assert.ok(review.hidden);
    assert.doesNotMatch(scope.textContent, /No text access|Receive only/);
    assert.equal(status.textContent, "Idle");
  }
  emit({ clipboard: null });
  assert.equal(status.textContent, "");
  assert.ok(clip.disabled && review.hidden);
});

test("Home shows clipboard directions separately, without implying delivery or changing permissions", async t => {
  const { peer, s, el, button, emit, calls } = await boot(t);
  const hint = () => el("[data-home-clipboard]").textContent;
  const second = { ...peer, name: "Studio", id: "9".repeat(64),
    their_perms: { ...peer.their_perms, clip_write: false } };
  const send = { ...peer, my_perms: { ...peer.my_perms, clip_write: false } };
  emit({ peers: [send] });
  assert.equal(hint(), "Send only · MacBook Ahmad → Office PC");
  assert.ok(!button("review-clipboard").hidden);
  emit({ peers: [send, second] });
  assert.equal(hint(), "Send only · MacBook Ahmad → Office PC\nReceive only · MacBook Ahmad ← Studio");
  emit({ peers: [peer, { ...second, online: false }] });
  assert.equal(hint(), "Both ways · MacBook Ahmad ↔ Office PC");
  emit({ peers:[{ ...peer, caps:["clip_text"] }] });
  assert.match(hint(), /Both ways.*Office PC\n.*update/);
  assert.ok(!button("review-clipboard").hidden);
  emit({ peers: [peer, second], clipboard: { ...s.clipboard, paused: true } });
  assert.doesNotMatch(hint(), /Office PC|Studio/);
  assert.equal(calls("peer_set_perms").length + calls("clipboard_send").length, 0);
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
