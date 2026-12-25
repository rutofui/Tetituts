import test from "node:test";
import assert from "node:assert/strict";
import { readRawFixtures } from "./harness.mjs";
import { showControl } from "../ui/lib/control.js";
import { sessionView, sessionReceiverLabel } from "../ui/lib/session.js";

const raw = readRawFixtures().state;
const [one, two] = raw.peers;
const state = { ...raw, controlled_by: null, focus: { mode: "local" } };
const local = ["focus_set", { target: { type: "local" } }];

test("control direction and receiver come from session state, independent of controller role", () => {
  const stationary = sessionView(state);
  assert.equal(stationary.kind, "local");
  assert.deepEqual([...stationary.receivers], [state.me.id]);
  assert.equal(stationary.command, null);
  const away = { ...state, focus: { mode: "remote", peer: one.id } };
  assert.deepEqual(sessionView(away), {
    kind: "remote", message: "Controlling Office PC", receivers: new Set([one.id]),
    command: local, label: "Return to this computer",
  });
  const inbound = { ...away, pointer_on: two.id, controlled_by: { peer: one.id } };
  assert.deepEqual(sessionView(inbound), {
    kind: "incoming", message: "Controlled by Office PC", receivers: new Set([state.me.id]),
    command: ["take_over"], label: "Take back control",
  });
  assert.equal(sessionView({ ...inbound, controlled_by: { peer: one.id, broadcast: true } }).message, "Receiving a broadcast from Office PC");
  const namesakes = [one, { ...two, name: " OFFICE   pc " }];
  assert.equal(sessionView({ ...away, peers: namesakes }).message, "Controlling Office PC · ID 33333333");
});

test("a saved shared pointer setting doesn't suppress local control on Linux", () => {
  const saved = { ...state, settings: { ...state.settings, shared_pointer: true } };
  assert.equal(sessionView(saved, "linux").kind, "local");
  assert.equal(showControl(saved, one, "linux"), true);
  for (const session of ["wayland", "x11", "headless"]) {
    const runtime = { ...saved, backends: { session } };
    assert.equal(sessionView(runtime, "windows").kind, "local");
    assert.equal(showControl(runtime, one, "windows"), true);
  }
  assert.equal(sessionView({ ...saved, backends: { session: "windows" } }, "linux").kind, "unknown");
  for (const os of ["macos", "windows"]) {
    assert.equal(sessionView(saved, os).kind, "unknown");
    assert.equal(showControl(saved, one, os), false);
  }
});

test("shared pointer uses the reported holder, including local, unknown and stale data", () => {
  const shared = { ...state, settings: { ...state.settings, shared_pointer: true } };
  assert.equal(sessionView(null).kind, "unknown");
  assert.deepEqual(sessionView(shared, "macos"), {
    kind: "unknown", message: "Pointer location unknown", receivers: new Set(), command: null, label: "",
  });
  const here = sessionView({ ...shared, pointer_on: state.me.id });
  assert.equal(here.command, null);
  assert.deepEqual([...here.receivers], [state.me.id]);
  assert.equal(here.message, "Pointer is on this computer");
  const there = sessionView({ ...raw, controlled_by: null, pointer_on: one.id });
  assert.deepEqual(there, {
    kind: "pointer", message: "Pointer is on Office PC", receivers: new Set([one.id]), label: "Bring pointer here", command: local,
  });
  assert.equal(sessionReceiverLabel(raw, there), "Pointer here");
  assert.equal(sessionView({ ...shared, pointer_on: two.id }).receivers.size, 0);
  const disconnected = sessionView({ ...shared, focus: { mode: "remote", peer: two.id } });
  assert.equal(disconnected.receivers.size, 0);
  assert.deepEqual(disconnected.command, local);
});

test("only confirmed active Broadcast members are highlighted and Stop stays available during startup", () => {
  const starting = sessionView({ ...state, focus: { mode: "broadcast", members: [] } });
  assert.equal(starting.message, "Starting Broadcast");
  assert.equal(starting.receivers.size, 0);
  assert.deepEqual(starting.command, ["broadcast_stop"]);
  assert.equal(starting.label, "Stop Broadcast");
  const peers = [one, { ...two, online: true }];
  for (const [mode, label] of [["keyboard", "Keyboard"], ["pointer", "Mouse"], ["both", "Mouse & keyboard"]]) {
    const snapshot = { ...state, peers, focus: { ...raw.focus, broadcast_mode: mode } };
    const live = sessionView(snapshot);
    assert.equal(sessionReceiverLabel(snapshot, live), label);
    assert.equal(live.message, `Broadcasting to 2 computers · ${label}`);
    assert.deepEqual(live.receivers, new Set([one.id, two.id]));
    const partial = sessionView({ ...snapshot, focus: { ...snapshot.focus, evicted: [two.id] } });
    assert.equal(partial.message, `Broadcasting to 1 computer · ${label}`);
    assert.deepEqual([...partial.receivers], [one.id]);
    assert.deepEqual(partial.command, ["broadcast_stop"]);
  }
});

test("all shared controllers are shown until input is blocked", () => {
  const active = { ...state, shared_controllers: [one, two].map(p => ({device:p.id, name:p.name})) };
  const incoming = sessionView(active);
  assert.equal(incoming.kind, "incoming");
  assert.deepEqual(incoming.command, ["take_over"]);
  for (const peer of [one, two]) assert.ok(incoming.message.includes(peer.name));
  const blocked = sessionView({ ...active, session_blocked: true });
  assert.equal(blocked.kind, "blocked");
  assert.equal(blocked.command, null);
  assert.equal(blocked.receivers.size, 0);
});
