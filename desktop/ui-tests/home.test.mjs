import test from "node:test";
import assert from "node:assert/strict";
import { createDocument, mountPanel, readRawFixtures, setupFake } from "./harness.mjs";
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
  shell.ctx.show("devices");
  assert.ok(!el('[data-panel="devices"]').hidden);
  assert.equal(el('[data-view="devices"]').getAttribute("aria-current"), "page");
  assert.equal(el('[data-nav="home"]').getAttribute("aria-current"), "page");
  shell.ctx.show("connect", { manual: true });
  assert.equal(el('[data-view="connect"]').getAttribute("aria-current"), "page");
  assert.equal(el('[data-nav="home"]').getAttribute("aria-current"), "page");
  assert.equal(el('[data-field="host"]').closest("details").hasAttribute("open"), true);
  el("[data-back]").click();
  assert.ok(!el('[data-panel="devices"]').hidden);
  el("[data-back]").click();
  assert.ok(!home.hidden && el("[data-back]").hidden);
});

test("First use offers one way to connect, and says that it accepts requests for 60 seconds", async t => {
  const { home, button, emit, calls, el } = await boot(t, { pairing_open() {} });
  emit({ peers: [], pairing: {} });
  const add = button("add-first");
  assert.equal(add.textContent, "Connect a computer");
  assert.equal(home.querySelector(`[id="${add.getAttribute("aria-describedby")}"]`).textContent,
    "This also lets another computer send a request for 60 seconds. You compare a code before sharing anything.");
  assert.deepEqual(home.querySelectorAll("button").filter(b => !b.closest("[hidden]")), [add]);
  assert.equal(calls("pairing_open").length, 0);
  add.click();
  await new Promise(setImmediate);
  assert.ok(home.hidden && !el('[data-panel="connect"]').hidden);
  assert.equal(calls("pairing_open").length, 1);
  assert.equal(calls("pair_with").length, 0);
});

test("Only Connect a computer has pairing controls. Home and Devices lead there", async t => {
  const { doc, home, button, emit, calls, el } = await boot(t, { pairing_open() {}, pairing_close() {} });
  const devices = el('[data-panel="devices"]'), connect = el('[data-panel="connect"]');
  const update = (pairing, peers) => emit({ pairing, ...(peers && { peers }) });
  const controls = root => ["pair", "pairing-open", "pairing-close", "pairing-retry", "check-pairing-status"]
    .flatMap(action => root.querySelectorAll(`[data-action="${action}"]`));
  const add = devices.querySelector('[data-action="add-device"]');
  const settle = () => new Promise(setImmediate);
  for (const peers of [undefined, []]) {
    update({}, peers);
    assert.equal(controls(home).length + controls(devices).length, 0);
    assert.ok(button("pairing-active").hidden);
    assert.equal(add.textContent, "Connect a computer");
  }
  // Every entrance accepts requests from the other computer at the same time.
  add.click();
  await settle();
  assert.ok(!connect.hidden);
  assert.equal(calls("pairing_open").length, 1);
  update({ open_until: Date.now() + 60_000, attempts_left: 3 });
  assert.match(button("pairing-active").textContent, /Accepting requests/);
  assert.match(add.textContent, /Accepting requests/);
  // Looking at the open window, going back or choosing the view again never restarts it.
  el('[data-view="connect"]').click();
  el('[data-view="home"]').click();
  button("pairing-active").click();
  assert.ok(!connect.hidden);
  el("[data-back]").click();
  assert.ok(!home.hidden);
  await settle();
  assert.equal(calls("pairing_open").length, 1);
  connect.querySelector('[data-action="pairing-close"]').click();
  await settle();
  update({ closed_reason: "closed" });
  assert.equal(calls("pairing_close").length, 1);
  assert.ok(button("pairing-active").hidden);
  {
    el('[data-view="devices"]').click();
    add.click();
    await settle();
    assert.equal(calls("pairing_open").length, 2);
    update({ open_until: Date.now() + 60_000 });
    update({ closed_reason: "expired" });
    el("[data-back]").click();
    assert.ok(!devices.hidden);
    el('[data-view="connect"]').click();
    await settle();
    assert.equal(calls("pairing_open").length, 3, "choosing the view asks to connect");
    update({ open_until: Date.now() + 60_000 });
    update({ closed_reason: "expired" });
    el('[data-view="connect"]').click();
    await settle();
    assert.equal(calls("pairing_open").length, 3, "choosing the current view does not");
  }
  assert.equal(calls("pairing_confirm").length, 0);
});

test("A failed first pairing window can be retried, and expiration never reopens it", async t => {
  let failures = 1;
  const { el, button, calls, emit } = await boot(t, {
    pairing_open() { if (failures-- > 0) throw new Error("Cannot receive requests yet"); },
  });
  t.mock.timers.enable({ apis: ["Date", "setTimeout"], now: Date.now() });
  const settle = () => new Promise(setImmediate);
  emit({ peers: [], pairing: {} });
  button("add-first").click();
  await settle();
  const connect = el('[data-panel="connect"]');
  const allow = connect.querySelector('[data-action="pairing-open"]');
  assert.match(connect.querySelector('[data-role="error"]').textContent, /Cannot receive requests yet/);
  assert.ok(!allow.hidden && !allow.hasAttribute("aria-disabled"));
  allow.click();
  await settle();
  assert.ok(connect.querySelector('[data-role="error"]').hidden);
  emit({ peers: [], pairing: { open_until: Date.now() + 2000 } });
  assert.ok(!button("pairing-active").hidden);
  t.mock.timers.tick(1000);
  assert.equal(connect.querySelector('[data-role="countdown"]').textContent, "0:01 left");
  t.mock.timers.tick(1100);
  assert.ok(!allow.hidden && connect.querySelector('[data-action="pairing-close"]').hidden);
  assert.match(connect.querySelector('[data-role="pairing-open"]').textContent, /60 seconds are over/);
  assert.ok(button("pairing-active").hidden);
  assert.equal(calls("pairing_open").length, 2);
  assert.equal(calls("pairing_close").length, 0);
});

test("An unavailable listener blocks incoming pairing and links directly to its setting", async t => {
  const { doc, s, button, emit, el, calls } = await boot(t, { pairing_open() {} });
  emit({ peers: [], pairing: {}, me: { ...s.me, listening: false } });
  button("add-first").click();
  await new Promise(setImmediate);
  const connect = el('[data-panel="connect"]');
  const allow = connect.querySelector('[data-action="pairing-open"]');
  assert.ok(!connect.hidden && allow.hasAttribute("disabled"));
  assert.equal(calls("pairing_open").length, 0);
  const open = connect.querySelector('[data-action="settings"]');
  assert.ok(!open.hidden);
  const setting = el('[data-field="listening"]');
  setting.focus = () => { doc.activeElement = setting; };
  open.click();
  assert.equal(doc.activeElement, setting);
  assert.ok(!el('[data-panel="settings"]').hidden);
  assert.equal(calls("set_listening").length, 0);
  emit({ peers: [], pairing: {} });
  assert.ok(!allow.hasAttribute("disabled") && open.hidden);
});

test("receiver window reasons guide a retry without reopening", async t => {
  const { el, emit, calls, s } = await boot(t);
  const text = () => el('[data-panel="connect"]').querySelector('[data-role="pairing-open"]').textContent;
  const closed = (closed_reason, extra = {}) => ({
    peers: [], pairing: { open_until: null, attempts_left: 0, closed_reason, ...extra },
  });
  for (const [reason, match] of [["attempts_exhausted", /No attempts left.*Accept requests again/],
    ["closed", /Stopped accepting requests/], ["expired", /60 seconds are over.*Accept requests again/]]) {
    emit(closed(reason));
    assert.match(text(), match, reason);
    emit(closed(reason, { awaiting_decision: true }));
    assert.match(text(), /pairing code/i);
    emit(closed(reason, { open_until: Date.now() + 60000, attempts_left: 3 }));
    assert.doesNotMatch(text(), /Stopped|are over|No attempts/);
    emit({ ...closed(reason), me: { ...s.me, listening: false } });
    assert.equal(text(), "");
  }
  assert.equal(calls("pairing_open").length, 0);
  assert.equal(calls("pairing_close").length, 0);
});

test("unrecognized receiver window reasons never expose raw values or inherited properties", async t => {
  const { el, emit } = await boot(t);
  for (const value of ["internal_private_detail", "__proto__", "constructor", "toString", ["expired"], {}]) {
    emit({ peers: [], pairing: { open_until: null, closed_reason: value } });
    assert.equal(el('[data-panel="connect"]').querySelector('[data-role="pairing-open"]').textContent, "");
  }
});

test("an active code review outlives admission without offering to open a new window", async t => {
  const { button, calls, emit, el } = await boot(t);
  const connect = el('[data-panel="connect"]');
  const allow = connect.querySelector('[data-action="pairing-open"]');
  const incoming = { peers: [], pairing: { open_until: null, closed_reason: "expired", awaiting_decision: true } };
  emit(incoming);
  assert.match(connect.querySelector('[data-role="pairing-open"]').textContent, /pairing code/i);
  assert.ok(allow.hidden && connect.querySelector('[data-action="pairing-close"]').hidden);
  assert.ok(button("pairing-active").hidden);
  allow.click();
  el('[data-view="connect"]').click();
  await new Promise(setImmediate);
  assert.equal(calls("pairing_open").length, 0);
  emit({ peers: [], pairing: { ...incoming.pairing, awaiting_decision: false } });
  assert.ok(!allow.hidden);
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
  // The only controllable computer offers its control without being selected.
  assert.equal(pc.getAttribute("aria-pressed"), "false");
  assert.ok(!details.hidden && button("close-details").hidden);
  pc.click();
  assert.equal(pc.getAttribute("aria-controls"), details.getAttribute("id"));
  assert.equal(pc.getAttribute("aria-expanded"), "true");
  const action = button("device-details");
  for (const options of [{ ctrlKey: true, altKey: true, shiftKey: true },
    { isComposing: true }, { keyCode: 229 }, { repeat: true }, { defaultPrevented: true }]) {
    assert.equal(press(action, "Escape", options), false);
  }
  assert.equal(press(button("choose-files"), "Escape"), false);
  assert.ok(!details.hidden);
  visits.length = 0;
  doc.activeElement = action;
  assert.equal(press(action, "Escape"), true);
  assert.ok(button("close-details").hidden);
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

test("Losing the last paired device while inspecting brings focus to Connect a computer", async t => {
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
  assert.ok(button("toggle-clipboard").disabled);
  button("toggle-clipboard").click();
  assert.equal(calls("clipboard_pause").length, 0);
  assert.match(el("[data-home-clipboard]").textContent, /paused.*locked/);
  emit({ session_blocked: false });
  assert.equal(button("toggle-clipboard").disabled, false);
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
  assert.match(controlReason(s, { ...peer, os: "linux", caps: [] }), /Request remote input access/);
  assert.match(controlReason(s, { ...peer, os: "macos", caps: [] }), /Accessibility/);
  assert.doesNotMatch(controlReason(s, { ...peer, os: "windows", caps: [] }), /Wayland|Accessibility/);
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
  assert.equal(scope.textContent, "No text access. Review access on both computers.");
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

test("The return shortcut uses the active session's key names before the WebView platform", async t => {
  const { shell, s, emit, el, peer } = await boot(t);
  const chord = { ctrl: true, alt: true, shift: false, meta: true, key: "KeyT" };
  const incoming = { controlled_by: { peer: peer.id }, settings: { ...s.settings, chord } };
  const hint = () => el("[data-session-shortcut]").textContent;
  for (const [reported, session, expected] of [
    ["windows", "macos", "Ctrl + Option + Cmd + T"],
    ["macos", "windows", "Ctrl + Alt + Win + T"],
    ["macos", "x11", "Ctrl + Alt + Super + T"],
    ["macos", "wayland", "In this window · Ctrl + Alt + Super + T"],
    ["macos", null, "Ctrl + Option + Cmd + T"],
    ["windows", "unknown", "Ctrl + Alt + Win + T"],
  ]) {
    shell.ctx.os = reported;
    emit({ ...incoming, backends: session ? { session } : undefined });
    assert.equal(hint(), expected, `session ${session} with ${reported} WebView`);
  }
});

test("Wayland receives the exact return chord inside Tetituts without a global grab", async t => {
  const { shell, doc, s, emit, el, calls, peer } = await boot(t, { take_over() {} });
  const chord = { ctrl: true, alt: true, shift: true, meta: false, key: "Escape" };
  const state = { backends: { session: "wayland" }, settings: { ...s.settings, chord } };
  const incoming = { ...state, controlled_by: { peer: peer.id } };
  const press = (extra = {}) => {
    let prevented = false, stopped = false;
    doc.dispatch("keydown", { isTrusted: true, code: "Escape", ctrlKey: true, altKey: true, shiftKey: true, metaKey: false,
      preventDefault() { prevented = true; }, stopImmediatePropagation() { stopped = true; }, ...extra });
    assert.equal(prevented, stopped);
    return prevented;
  };
  const hint = () => el("[data-session-shortcut]").textContent;
  for (const change of [state, { ...state, focus: { mode: "remote", peer: peer.id } },
    { ...incoming, session_blocked: true }, { ...incoming, backends: { session: "x11" } }]) {
    emit(change);
    assert.equal(press(), false);
    assert.doesNotMatch(hint(), /in this window/i);
  }
  emit(incoming);
  assert.match(hint(), /in this window.*Ctrl.*Alt.*Shift.*Esc/i);
  for (const extra of [{ isTrusted: false }, { isComposing: true }, { keyCode: 229 }, { getModifierState: k => k === "AltGraph" },
    { code: "KeyT" }, { metaKey: true }, { altKey: false }, { shiftKey: false }, { ctrlKey: false }]) {
    assert.equal(press(extra), false);
  }
  assert.equal(calls("take_over").length, 0);
  assert.equal(press(), true);
  press({ repeat: true });
  press();
  assert.equal(calls("take_over").length, 1);
  emit(state);
  assert.equal(press(), false);
  emit({ ...incoming, controlled_by: { peer: peer.id, broadcast: true },
    settings: { ...state.settings, chord: { ...chord, key: "KeyT", alt: false } } });
  assert.equal(press(), false);
  assert.equal(press({ code: "KeyT", altKey: false }), true);
  assert.equal(calls("take_over").length, 2);
  assert.equal(calls("focus_set").length, 0);
  assert.equal(calls("broadcast_stop").length, 0);
  shell.stop();
  assert.equal(press({ code: "KeyT", altKey: false }), false);
});

test("Wayland handles a compositor-reserved Escape release only during the same incoming chord", async t => {
  const { doc, s, emit, calls, peer } = await boot(t, { take_over() {} });
  const incoming = { controlled_by: { peer: peer.id }, backends: { session: "wayland" },
    settings: { ...s.settings, chord: { ctrl: true, alt: true, shift: true, meta: false, key: "Escape" } } };
  const send = (code, phase = "keydown", extra = {}) => {
    let handled = false;
    doc.dispatch(phase, { isTrusted: true, code, ctrlKey: true, altKey: true, shiftKey: true,
      preventDefault() { handled = true; }, stopImmediatePropagation() {}, ...extra });
    return handled;
  };
  const release = () => send("Escape", "keyup");
  emit(incoming);
  assert.ok(!release());
  send("ShiftLeft", "keydown", { keyCode: 229 });
  assert.ok(!release());
  send("ShiftLeft");
  assert.ok(!send("Escape", "keyup", { keyCode: 229 }));
  send("ShiftLeft");
  emit({ ...incoming, controlled_by: { peer: s.peers[1].id } });
  assert.ok(!release());
  emit(incoming);
  send("ShiftLeft");
  emit({ ...incoming, peers: [{ ...peer, session: "renewed" }] });
  assert.ok(!release());
  emit(incoming);
  send("AltLeft");
  emit({ ...incoming, session_blocked: true });
  emit(incoming);
  assert.ok(!release());
  send("ShiftLeft");
  send("Escape", "keydown", { altKey: false });
  assert.ok(!release());
  send("ShiftLeft");
  assert.ok(!send("Escape", "keyup", { ctrlKey: false }));
  assert.equal(calls("take_over").length, 0);
  send("ControlRight");
  assert.ok(release());
  assert.ok(!release());
  assert.equal(calls("take_over").length, 1);
  emit({});
  emit(incoming);
  send("AltLeft");
  assert.ok(send("Escape"));
  assert.ok(!release());
  assert.equal(calls("take_over").length, 2);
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
  assert.doesNotMatch(hint(), /tray/i);
  assert.equal(el("[data-session-return]").textContent, "Take back control");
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

test("Home offers only the relevant repair for each shared pointer blocker", async t => {
  const { shell, s, home, emit, button, select, peer, calls } = await boot(t);
  const repair = button("fix-control");
  const detail = () => home.querySelector('[id="home-details"]').querySelector("p").textContent;
  const state = {
    settings: { ...s.settings, shared_pointer: true },
    me: { ...s.me, controller: false },
    backends: { session: "windows", caps: ["control_source", "shared_pointer"] },
  };
  select(peer.id).click();
  emit(state);
  assert.equal(repair.getAttribute("data-route"), "sharedPointer");
  peer.caps.push("shared_pointer");
  emit({ ...state, layout: { ...s.layout, routes: [] } });
  assert.match(detail(), /Arrange displays/);
  assert.equal(repair.getAttribute("data-route"), "layout");
  emit({ ...state, capture: "failed" });
  assert.equal(repair.getAttribute("data-route"), "capture");
  assert.match(detail(), /Retry/);
  repair.click();
  assert.equal(shell.ctx.state.get().capture, "failed");
  assert.equal(calls("retry_capture").length, 0);
  shell.ctx.show("home");
  emit({ ...state, backends: { session: "macos" }, os_permissions: { listen_events: "denied" } });
  assert.equal(repair.getAttribute("data-route"), "onboarding");
  peer.my_perms.control = false;
  emit(state);
  assert.equal(repair.getAttribute("data-route"), "permissions");
  assert.match(detail(), /both directions/);
  emit({ ...state, session_blocked: true });
  assert.ok(repair.hidden);
  assert.equal(calls("focus_set").length + calls("peer_set_perms").length, 0);
});

test("empty capabilities and a stopped adapter cannot dispatch a focus request", async t => {
  const { shell, s, emit, select, peer, calls, button } = await boot(t);
  select(peer.id).click();
  for (const change of [{ capture: "failed" }, { capture: "starting" }, { capture: "permission_denied" },
    { backends: { session: "headless", caps: [] } }, { peers: [{ ...peer, caps: [] }] }]) {
    emit(change);
    assert.ok(button("control-peer").hidden);
    assert.equal(await shell.ctx.controlPeer(peer.id), false);
  }
  emit({ ...s, capture: "running" });
  assert.equal(button("control-peer").hidden, false);
  assert.equal(calls("focus_set").length, 0);
});

const settleClipboard = () => new Promise(resolve => setImmediate(resolve));

function focusClipboard(m) {
  for (const control of [m.button("toggle-clipboard"), m.button("clipboard-check")]) {
    if (control) control.focus = () => { m.doc.activeElement = control; };
  }
  m.button("toggle-clipboard").focus();
}

for (const paused of [false, true]) for (const lostReply of [false, true]) {
  test(`clipboard recovery reads back a missing event, paused=${paused}, lost reply=${lostReply}`, async t => {
    let stored = paused, failLate;
    const m = await boot(t, s => ({
      app_state: () => ({ ...s, clipboard: { status: "idle", paused: stored } }),
      clipboard_pause({ on }) {
        stored = on;
        if (lostReply) return new Promise((_, reject) => { failLate = reject; });
      },
    }));
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const toggle = m.button("toggle-clipboard");
    const control = m.el('[data-fk="c|pause"]');
    const initialReads = m.calls("app_state").length;
    focusClipboard(m);
    toggle.click();
    control.click();
    assert.equal(m.calls("clipboard_pause").length, 1);
    assert.equal(stored, !paused);
    t.mock.timers.tick(4999);
    assert.equal(m.calls("app_state").length, initialReads);
    t.mock.timers.tick(1);
    await settleClipboard();
    assert.equal(m.calls("app_state").length, initialReads + 1);
    assert.equal(toggle.getAttribute("aria-checked"), String(paused));
    assert.equal(toggle.hidden, false);
    assert.equal(m.doc.activeElement, toggle);
    assert.equal(control.textContent, stored ? "Resume sharing" : "Pause sharing");
    assert.equal(m.el("[data-clip-switch-state]").textContent, stored ? "Paused" : "On");
    failLate?.(Error("late reply"));
    await settleClipboard();
    t.mock.timers.tick(20000);
    assert.equal(m.calls("app_state").length, initialReads + 1);
    assert.equal(m.calls("clipboard_pause").length, 1);
    assert.doesNotMatch(m.el("[data-clip-msg]").textContent, /late reply/);
  });
}

for (const paused of [false, true]) {
  test(`clipboard recovery offers one shared status check without guessing, paused=${paused}`, async t => {
    let started = false, retry, reads = 0;
    const m = await boot(t, s => ({
      app_state() {
        const view = { ...s, clipboard: { status: "idle", paused: started ? !paused : paused } };
        if (!started) return view;
        if (++reads === 1) throw Error("offline");
        return new Promise(resolve => { retry = () => resolve(view); });
      },
      clipboard_pause() { started = true; return new Promise(() => {}); },
    }));
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const toggle = m.button("toggle-clipboard");
    const control = m.el('[data-fk="c|pause"]');
    focusClipboard(m);
    toggle.click();
    const hint = expected => {
      const send = m.el(`[data-fk="c|send|${m.peer.id}"]`);
      assert.equal(send.getAttribute("aria-disabled"), "true");
      assert.match(send.getAttribute("data-tooltip") ?? "", expected);
      assert.match(send.getAttribute("aria-label") ?? "", expected);
      assert.doesNotMatch(send.getAttribute("aria-label"), /sharing paused/i);
    };
    hint(/checking|pausing|resuming/i);
    t.mock.timers.tick(5000);
    await settleClipboard();
    const check = m.button("clipboard-check");
    assert.equal(reads, 1);
    assert.equal(toggle.hidden, true);
    assert.equal(check.hidden, false);
    assert.equal(m.doc.activeElement, check);
    assert.equal(m.el("[data-clip-switch-state]").textContent, "");
    assert.match(m.el("[data-home-clipboard]").textContent, /status unknown.*sensitive text/i);
    assert.doesNotMatch(m.el("[data-clip-status]").textContent, /stay local|Both ways/);
    hint(/unknown/i);
    assert.equal(control.textContent, "Check status");
    for (const action of [check, control]) {
      assert.equal(action.getAttribute("aria-label"), "Check status of clipboard sharing");
      assert.ok(action.getAttribute("aria-label").startsWith(action.textContent));
    }
    const send = m.el(`[data-fk="c|send|${m.peer.id}"]`);
    assert.equal(send.getAttribute("aria-disabled"), "true");
    send.click();
    toggle.click();
    check.click();
    control.click();
    assert.equal(check.getAttribute("aria-busy"), "true");
    assert.equal(control.getAttribute("aria-busy"), "true");
    assert.equal(reads, 2);
    hint(/checking/i);
    retry();
    await settleClipboard();
    assert.equal(reads, 2);
    assert.equal(check.hidden, true);
    assert.equal(toggle.hidden, false);
    assert.equal(m.doc.activeElement, toggle);
    assert.equal(toggle.getAttribute("aria-checked"), String(paused));
    assert.equal(control.textContent, paused ? "Pause sharing" : "Resume sharing");
    assert.equal(m.calls("clipboard_pause").length, 1);
    const refreshed = m.el(`[data-fk="c|send|${m.peer.id}"]`);
    assert.doesNotMatch(refreshed.getAttribute("aria-label") ?? "", /unknown|checking clipboard/i);
    assert.equal(m.calls("clipboard_send").length, 0);
  });
}

test("clipboard recovery lets a newer state win over a delayed read", async t => {
  let started = false, finish;
  const m = await boot(t, s => ({
    app_state() {
      const view = { ...s, clipboard: { status: "idle", paused: true } };
      if (!started) return view;
      return new Promise(resolve => { finish = () => resolve(view); });
    },
    clipboard_pause() { started = true; },
  }));
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const toggle = m.button("toggle-clipboard");
  toggle.click();
  t.mock.timers.tick(5000);
  assert.equal(typeof finish, "function");
  m.emit({ clipboard: { status: "idle", paused: false } });
  finish();
  await settleClipboard();
  assert.equal(m.el("[data-clip-switch-state]").textContent, "On");
  assert.equal(toggle.getAttribute("aria-checked"), "true");
  assert.equal(toggle.hidden, false);
  assert.equal(m.calls("clipboard_pause").length, 1);
});

test("clipboard recovery remains available when a state read itself times out", async t => {
  let started = false;
  const m = await boot(t, s => ({
    app_state: () => started ? new Promise(() => {}) : { ...s, clipboard: { status: "idle", paused: true } },
    clipboard_pause() { started = true; },
  }));
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const initialReads = m.calls("app_state").length;
  m.button("toggle-clipboard").click();
  t.mock.timers.tick(5000);
  await settleClipboard();
  t.mock.timers.tick(8000);
  await settleClipboard();
  assert.equal(m.calls("app_state").length, initialReads + 1);
  const check = m.button("clipboard-check");
  assert.equal(check.hidden, false);
  assert.equal(check.hasAttribute("aria-busy"), false);
  assert.match(m.el("[data-home-clipboard]").textContent, /status unknown/i);
  m.emit({ clipboard: { status: "idle", paused: false } });
  assert.equal(check.hidden, true);
  assert.equal(m.button("toggle-clipboard").getAttribute("aria-checked"), "true");
  assert.equal(m.calls("clipboard_pause").length, 1);
});

test("clipboard recovery checks a rejected command and leaves a fresh action for the user", async t => {
  let requests = 0;
  const m = await boot(t, s => ({
    app_state: () => ({ ...s, clipboard: { status: "idle", paused: false } }),
    clipboard_pause() { if (++requests === 1) throw Error("Settings unavailable"); },
  }));
  const toggle = m.button("toggle-clipboard");
  const control = m.el('[data-fk="c|pause"]');
  const before = m.calls("app_state").length;
  toggle.click();
  await settleClipboard();
  assert.equal(m.calls("app_state").length, before + 1);
  assert.match(m.el("[data-clip-msg]").textContent, /Could not pause sharing.*Settings unavailable/);
  assert.equal(toggle.getAttribute("aria-checked"), "true");
  assert.equal(control.textContent, "Pause sharing");
  control.dispatch("click", { detail: 2 });
  toggle.dispatch("click", { detail: 2 });
  assert.equal(requests, 1);
  control.click();
  assert.equal(requests, 2);
  m.emit({ clipboard: { status: "idle", paused: true } });
  assert.equal(m.el("[data-clip-msg]").textContent, "");
  assert.equal(control.textContent, "Resume sharing");
});

test("clipboard recovery holds manual sends through an incomplete read and a late error", async t => {
  let reject;
  const m = await boot(t, s => ({
    app_state: () => ({ ...s, clipboard: reject ? { status: "idle" } : { status: "idle", paused: false } }),
    clipboard_pause: () => new Promise((_, fail) => { reject = fail; }),
  }));
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const control = m.el('[data-fk="c|pause"]');
  m.shell.ctx.show("transfer");
  control.click();
  t.mock.timers.tick(5000);
  await settleClipboard();
  reject(Error("late response"));
  await settleClipboard();
  assert.equal(control.textContent, "Check status");
  assert.match(m.el("[data-clip-msg]").textContent, /status unknown/i);
  assert.equal(m.button("toggle-clipboard").hidden, true);
  m.el(`[data-fk="c|send|${m.peer.id}"]`).click();
  assert.equal(m.calls("clipboard_send").length, 0);
  m.emit({ clipboard: { status: "idle", paused: true } });
  assert.equal(control.textContent, "Resume sharing");
  assert.equal(control.hasAttribute("aria-label"), false);
  assert.equal(m.calls("clipboard_pause").length, 1);
});

test("clipboard recovery yields to a system lock, then preserves the reported pause on unlock", async t => {
  let finish, started = false;
  const m = await boot(t, s => ({
    app_state() {
      const view = { ...s, clipboard: { status: "idle", paused: !started } };
      return started ? new Promise(resolve => { finish = () => resolve(view); }) : view;
    },
    clipboard_pause() { started = true; },
  }));
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const toggle = m.button("toggle-clipboard");
  toggle.click();
  t.mock.timers.tick(5000);
  const check = m.button("clipboard-check");
  assert.equal(check.getAttribute("aria-busy"), "true");
  m.emit({ session_blocked: true, clipboard: { status: "idle", paused: true } });
  assert.equal(check.hidden, true);
  assert.equal(toggle.disabled, true);
  finish();
  await settleClipboard();
  assert.equal(m.shell.ctx.state.get().session_blocked, true);
  assert.equal(toggle.getAttribute("aria-checked"), "false");
  m.emit({ session_blocked: false, clipboard: { status: "idle", paused: true } });
  assert.equal(toggle.disabled, false);
  assert.equal(toggle.getAttribute("aria-checked"), "false");
  assert.equal(m.calls("clipboard_pause").length, 1);
});

for (const paused of [false, true]) for (const timing of ["after read", "during read", "event", "rejected", "missing reply", "lagging snapshot"]) {
  test(`a clipboard command outlives the first state check ${timing} paused=${paused}`, async t => {
    let changed = false, writes = 0, reads = 0, resolveWrite, rejectWrite, finishRead;
    const m = await boot(t, s => ({
      app_state() {
        const view = { ...s, clipboard: { paused: changed ? !paused : paused, status: "idle" },
          settings_rev: changed ? 13 : 12 };
        if (writes && ++reads === 1 && timing === "during read") {
          return new Promise(resolve => { finishRead = () => resolve(view); });
        }
        return view;
      },
      clipboard_pause({ on }) {
        writes++;
        assert.equal(on, !paused);
        return new Promise((done, fail) => { resolveWrite = done; rejectWrite = fail; });
      },
    }));
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const send = () => m.el(`[data-fk="c|send|${m.peer.id}"]`);
    const toggle = m.button("toggle-clipboard");
    const control = m.el('[data-fk="c|pause"]');
    m.shell.ctx.show("transfer");
    control.click();
    await settleClipboard();
    m.shell.ctx.show("home");
    if (timing === "lagging snapshot") {
      resolveWrite();
      await settleClipboard();
    }
    t.mock.timers.tick(5000);
    await settleClipboard();
    assert.equal(reads, 1);
    assert.ok(toggle.hidden);
    m.emit({ clipboard: { paused, status: "idle" }, settings_rev: 12 });
    m.shell.ctx.show("transfer");
    assert.equal(send().getAttribute("aria-disabled"), "true");
    send().click();
    toggle.click();
    assert.equal(m.calls("clipboard_send").length, 0);
    assert.equal(writes, 1);
    if (timing === "during read") {
      changed = true;
      resolveWrite();
      await settleClipboard();
      finishRead();
    } else if (timing === "after read") {
      changed = true;
      resolveWrite();
    } else if (timing === "rejected") {
      rejectWrite({ message: "Could not save changes" });
    } else if (timing === "event") {
      m.emit({ clipboard: { paused: !paused, status: "idle" }, settings_rev: 13 });
      rejectWrite({ message: "Late error" });
    } else {
      t.mock.timers.tick(30000);
      await settleClipboard();
      assert.ok(toggle.hidden);
      assert.match(m.el("[data-clip-msg]").textContent, /unknown/i);
      assert.equal(send().getAttribute("aria-disabled"), "true");
      send().click();
      changed = true;
      control.click();
    }
    await settleClipboard();
    t.mock.timers.tick(30000);
    await settleClipboard();
    assert.equal(toggle.hidden, false);
    assert.equal(toggle.getAttribute("aria-checked"), String(timing === "rejected" ? !paused : paused));
    assert.equal(control.textContent, (timing === "rejected" ? paused : !paused) ? "Resume sharing" : "Pause sharing");
    assert.doesNotMatch(m.el("[data-clip-msg]").textContent, /unknown|Late error/i);
    assert.equal(reads, timing === "event" ? 1 : 2);
    assert.equal(m.calls("clipboard_send").length, 0);
    assert.equal(writes, 1);
  });
}

for (const paused of [false, true]) {
  for (const order of ["reply first", "read first", "during read", "older desktop", "later tray change"]) {
    test(`clipboard policy cannot be confirmed by an unrelated settings revision ${order} paused=${paused}`, async t => {
      let cachedRev = 12, finish, releaseRead, reads = 0, writes = 0;
      const m = await boot(t, s => {
        s.settings_rev = 12;
        s.settings.clipboard_paused = paused;
        s.clipboard = { status: "idle", paused };
        const view = () => ({
          ...s, settings_rev: cachedRev,
          settings: { ...s.settings, name: cachedRev >= 13 ? "Studio East" : "Studio West",
            clipboard_paused: cachedRev === 14 ? !paused : paused },
          clipboard: { status: "idle", paused: cachedRev === 14 ? !paused : paused },
        });
        return {
          app_state() {
            if (writes && ++reads === 1 && order === "during read") {
              const previous = view();
              return new Promise(resolve => { releaseRead = () => resolve(previous); });
            }
            return view();
          },
          settings_set({ patch }) {
            assert.equal(patch.name.after, "Studio East");
            cachedRev = 13;
            return { settings_rev: 13, settings: view().settings };
          },
          clipboard_pause({ on }) {
            writes++;
            assert.equal(on, !paused);
            return new Promise(resolve => { finish = () => resolve(order === "older desktop" ? null : { settings_rev: 14 }); });
          },
        };
      });
      m.shell.ctx.show("settings");
      const panel = m.el('[data-panel="settings"]');
      const name = panel.querySelector('[data-field="name"]');
      name.value = "Studio East";
      name.dispatch("input");
      panel.querySelector('[data-action="save-name"]').click();
      await settleClipboard();
      assert.equal(cachedRev, 13);
      assert.equal(m.shell.ctx.state.get().settings_rev, 12);
      t.mock.timers.enable({ apis: ["setTimeout"] });
      m.shell.ctx.show("transfer");
      const control = m.el('[data-fk="c|pause"]');
      const toggle = m.button("toggle-clipboard");
      control.click();
      m.shell.ctx.show("home");
      await settleClipboard();
      if (order === "reply first") {
        finish();
        await settleClipboard();
      }
      t.mock.timers.tick(5000);
      await settleClipboard();
      if (order !== "reply first") {
        t.mock.timers.tick(1500);
        finish();
        await settleClipboard();
        releaseRead?.();
        await settleClipboard();
      }
      assert.ok(toggle.hidden);
      assert.ok(!m.button("clipboard-check").hidden);
      assert.match(m.el("[data-home-clipboard]").textContent, /unknown/i);
      m.shell.ctx.show("transfer");
      const send = () => m.el(`[data-fk="c|send|${m.peer.id}"]`);
      assert.equal(control.textContent, "Check status");
      assert.equal(send().getAttribute("aria-disabled"), "true");
      send().click();
      t.mock.timers.tick(30000);
      await settleClipboard();
      assert.ok(toggle.hidden);
      assert.equal(m.calls("clipboard_send").length, 0);
      assert.equal(writes, 1);
      cachedRev = order === "later tray change" ? 15 : 14;
      control.click();
      await settleClipboard();
      assert.equal(toggle.hidden, false);
      assert.equal(toggle.getAttribute("aria-checked"), String(cachedRev === 14 ? paused : !paused));
      assert.equal(writes, 1);
      assert.equal(m.calls("clipboard_send").length, 0);
    });
  }
}

for (const paused of [false, true]) {
  for (const when of ["after unlock", "during lock", "before lock", "across a check", "unlock confirmed", "older desktop", "denied"]) {
    test(`locking the session does not confirm a clipboard change ${when} paused=${paused}`, async t => {
      let finish, release, cachedRev = 12, locked = false, reads = 0;
      let view;
      const m = await boot(t, s => {
        s.settings_rev = 12;
        s.settings.clipboard_paused = paused;
        s.clipboard = { status: "idle", paused };
        view = () => ({
          ...s, session_blocked: locked, settings_rev: cachedRev,
          settings: { ...s.settings, clipboard_paused: cachedRev === 14 ? !paused : paused },
          clipboard: { status: "idle", paused: locked || (cachedRev === 14 ? !paused : paused) },
        });
        return {
          app_state() {
            if (cachedRev >= 13 && ++reads === 1 && when === "across a check") {
              const saved = view();
              return new Promise(resolve => { release = () => resolve(saved); });
            }
            return view();
          },
          clipboard_pause({ on }) {
            assert.equal(on, !paused);
            return new Promise((resolve, reject) => {
              finish = () => when === "denied" ? reject({ code: "gagal_simpan", message: "Not saved." })
                : resolve(when === "older desktop" ? null : { settings_rev: 14 });
            });
          },
        };
      });
      t.mock.timers.enable({ apis: ["setTimeout"] });
      const step = async ms => { t.mock.timers.tick(ms); await settleClipboard(); };
      m.shell.ctx.show("transfer");
      const sharing = m.el('[data-fk="c|pause"]');
      const toggle = m.button("toggle-clipboard");
      const send = () => m.el(`[data-fk="c|send|${m.peer.id}"]`);
      sharing.click();
      await settleClipboard();
      m.shell.ctx.show("home");
      cachedRev = 13;
      if (when === "before lock") { finish(); await settleClipboard(); }
      if (when === "across a check") await step(5100);
      locked = true;
      m.emit(view());
      if (when === "during lock" || when === "denied") { finish(); await settleClipboard(); }
      await step(5300);
      assert.match(m.el("[data-home-clipboard]").textContent, /paused.*locked/i);
      assert.ok(toggle.disabled);
      assert.equal(sharing.getAttribute("aria-disabled"), "true");
      sharing.click();
      assert.equal(m.calls("clipboard_pause").length, 1);
      locked = false;
      if (when === "unlock confirmed") cachedRev = 14;
      m.emit(view());
      if (!["before lock", "during lock", "denied"].includes(when)) finish();
      release?.();
      await settleClipboard();
      if (cachedRev === 13 && when !== "denied") {
        assert.ok(toggle.hidden, "the pre-lock snapshot does not confirm this change");
        assert.ok(!m.button("clipboard-check").hidden);
        assert.match(m.el("[data-home-clipboard]").textContent, /unknown|checking/i);
        m.shell.ctx.show("transfer");
        assert.equal(sharing.textContent, "Check status");
        assert.equal(send().getAttribute("aria-disabled"), "true");
        send().click();
        await step(5000);
        assert.equal(m.calls("clipboard_send").length, 0);
        cachedRev = 14;
        m.emit(view());
      }
      assert.ok(!toggle.hidden);
      assert.equal(toggle.getAttribute("aria-checked"), String(when === "denied" ? !paused : paused));
      assert.equal(m.calls("clipboard_pause").length, 1);
      assert.equal(m.calls("clipboard_send").length, 0);
    });
  }
}

test("Held Enter cannot reopen device details after focus returns or repeat another workspace action", async t => {
  const { doc, select, peer, button, calls } = await boot(t);
  const key = select(peer.id);
  key.focus = () => { doc.activeElement = key; };
  key.click();
  assert.equal(key.getAttribute("aria-expanded"), "true");
  button("close-details").click();
  assert.equal(doc.activeElement, key);
  const blocked = (target, repeat) => {
    let prevented = false;
    target.dispatch("keydown", { key: "Enter", repeat, preventDefault() { prevented = true; } });
    return prevented;
  };
  if (!blocked(key, true)) key.click();
  assert.equal(key.getAttribute("aria-expanded"), "false");
  assert.equal(calls("focus_set").length, 0);
  for (const target of doc.querySelectorAll("button")) {
    const label = target.getAttribute("data-action") ?? target.getAttribute("data-nav") ?? target.textContent;
    assert.ok(blocked(target, true), label);
    assert.ok(!blocked(target, false), label);
  }
  if (!blocked(key, false)) key.click();
  assert.equal(key.getAttribute("aria-expanded"), "true");
});

test("Home names the missing macOS permissions before anything is controlled", async t => {
  const s = readRawFixtures().state;
  s.me.controller = true;
  s.settings.shared_pointer = false;
  s.os_permissions = { ...s.os_permissions, accessibility: "granted", post_events: "granted", listen_events: "denied" };
  const shown = [];
  const m = await mountPanel("home", { ctx: { os: "macos", show: (...args) => shown.push(args) } });
  t.after(() => m.panel.unmount());
  const setup = () => m.root.querySelector('[data-role="setup"]');
  const text = () => m.root.querySelector('[id="home-setup-text"]').textContent;
  const backends = { ...s.backends, session: "macos" };
  m.panel.update({ ...s, backends, peers: [] });
  assert.ok(!setup().hidden && setup().parent.contains(m.root.querySelector('[data-action="add-first"]')));
  assert.match(text(), /1 of 2 done/);
  m.root.querySelector('[data-action="setup-permissions"]').click();
  assert.deepEqual(shown, [["onboarding"]]);
  m.panel.update({ ...s, backends });
  assert.ok(!setup().hidden && setup().parent.contains(m.root.querySelector('[id="home-details"]')));
  m.root.querySelector(`[data-select="${s.me.id}"]`).click();
  assert.ok(setup().hidden, "the selected computer explains itself");
  m.root.querySelector('[data-action="close-details"]').click();
  assert.ok(!setup().hidden);
  m.panel.update({ ...s, backends, os_permissions: { ...s.os_permissions, listen_events: "granted" } });
  assert.ok(setup().hidden);
  m.panel.update({ ...s, backends: { ...s.backends, session: "windows" } });
  assert.ok(setup().hidden, "only macOS needs this");
});
