import test from "node:test";
import assert from "node:assert/strict";
import { createTransferTracker } from "../ui/lib/transfers.js";
import { foldName, keepBothName, publishNameIssue, utf8Length } from "../ui/lib/validation.js";

function transfer(offer, type, fields = {}) {
  return Object.freeze({
    offer, direction: "receive", label: "file.txt", state: Object.freeze({ type }), ...fields,
  });
}

const snapshot = (...transfers) => Object.freeze({ transfers: Object.freeze(transfers) });

test("partial progress updates only its own transfer and cannot grant file dragging", () => {
  const tracker = createTransferTracker();
  const first = transfer("a", "running", { done: 0, total: 1024 });
  const other = transfer("b", "offered");
  const initial = tracker.snapshot(snapshot(first, other), 0);
  const event = Object.freeze({ type: "progress", offer: "a", done: 512, can_drag: true });
  const next = tracker.event(initial, event, 500);
  assert.equal(initial.transfers[0].done, 0);
  assert.deepEqual(next.transfers[0], { ...first, done: 512 });
  assert.equal(next.transfers[1], other);
  assert.equal(tracker.event(next, { offer: "unknown" }, 600), null);
  assert.equal(tracker.event(null, event, 600), null);
});

test("a replay cannot release a reused ID, and each panel owns its own history", () => {
  const tracker = createTransferTracker();
  const other = createTransferTracker();
  const old = transfer("a", "done", { can_drag: true, can_reveal: true });
  const stored = snapshot(old);
  tracker.snapshot(stored, 0);
  other.snapshot(stored, 0);
  tracker.dismiss(stored.transfers, ["a"]);
  assert.deepEqual(tracker.visible(stored.transfers), []);
  assert.deepEqual(other.visible(stored.transfers), [old]);

  const active = transfer("a", "offered", { label: "second.txt" });
  const blocked = tracker.event(stored, active, 10);
  assert.deepEqual(blocked.transfers[0], { ...old, can_reveal: false, can_drag: false });
  assert.equal(tracker.event(blocked, old, 20), null);
  assert.deepEqual(tracker.snapshot(stored, 30), blocked);
  assert.equal(other.snapshot(stored, 30), stored);
  const next = tracker.snapshot(snapshot(active), 40);
  assert.deepEqual(tracker.visible(next.transfers), [active]);
  assert.equal(tracker.event(next, transfer("a", "running"), 50).transfers[0].state.type, "running");
});

test("phase deadlines only shrink until a new phase or an authoritative reset", () => {
  const tracker = createTransferTracker();
  const offered = transfer("a", "offered", { answer_in_ms: 1000 });
  const conflict = transfer("a", "conflict", { answer_in_ms: 8000 });
  const state = tracker.snapshot(snapshot(offered), 100);
  tracker.event(state, { offer: "a", answer_in_ms: 1 }, 200);
  tracker.snapshot(state, 400);
  assert.equal(tracker.deadline("a"), 1100);
  tracker.snapshot(snapshot({ ...offered, answer_in_ms: 50 }), 500);
  assert.equal(tracker.deadline("a"), 550);
  tracker.event(state, conflict, 510);
  assert.equal(tracker.deadline("a"), undefined);
  tracker.snapshot(snapshot(conflict), 520);
  assert.equal(tracker.deadline("a"), 8520);
  tracker.snapshot(snapshot(transfer("a", "conflict")), 530);
  assert.equal(tracker.deadline("a"), undefined);
});

test("sorting and dismissing history preserve source order and active transfers", () => {
  const tracker = createTransferTracker();
  const source = snapshot(transfer("done", "done"), transfer("run", "running"),
    transfer("later", "offered", { answer_in_ms: 5000 }), transfer("soon", "conflict", { answer_in_ms: 10 }));
  tracker.snapshot(source, 100);
  const visible = () => tracker.visible(source.transfers).map(t => t.offer);
  assert.deepEqual(visible(), ["soon", "later", "run", "done"]);
  tracker.dismiss(source.transfers, ["run", "done"]);
  assert.deepEqual(visible(), ["soon", "later", "run"]);
  tracker.snapshot(snapshot(), 200);
  assert.equal(tracker.deadline("soon"), undefined);
  tracker.snapshot(source, 300);
  assert.deepEqual(visible(), ["soon", "later", "run", "done"]);
});

test("speed estimates expire after a stall and reset on rewind or removal", () => {
  const tracker = createTransferTracker();
  const running = transfer("a", "running", { done: 0, total: 2048 });
  let view = tracker.snapshot(snapshot(running), 0);
  const step = (done, at) => {
    view = tracker.event(view, { offer: "a", done }, at);
    return tracker.estimate(view.transfers[0], at);
  };
  const empty = { text: "", wake: Infinity };
  assert.deepEqual(step(256, 250), empty);
  assert.deepEqual(step(512, 500), { text: "1.0 KB/s · About 2s left", wake: 3000 });
  assert.deepEqual(tracker.estimate(view.transfers[0], 3501), empty);
  assert.deepEqual(step(768, 4000), empty);
  assert.equal(step(1024, 4500).wake, 3000);
  assert.deepEqual(step(128, 4600), empty);
  assert.equal(step(512, 5100).wake, 3000);
  tracker.snapshot(snapshot(), 5200);
  assert.deepEqual(tracker.estimate(running, 5300), empty);
});

test("suggested names keep the extension, count upward and stay valid", () => {
  const used = names => new Set(names.map(foldName));
  for (const [entry, taken, expected] of [
    ["report.pdf", [], "report (2).pdf"],
    ["report.pdf", ["REPORT (2).PDF"], "report (3).pdf"],
    ["report (7).pdf", [], "report (8).pdf"],
    ["archive.tar.gz", [], "archive (2).tar.gz"],
    [".gitignore", [], ".gitignore (2)"],
    ["Photos", [], "Photos (2)"],
    ["Version 1.5 notes", [], "Version 1.5 notes (2)"],
    // The storage layer reserves this prefix, so no numbered name can work.
    [".tetituts-cache", [], ""],
  ]) assert.equal(keepBothName(entry, used(taken)), expected, entry);
  const long = keepBothName("é".repeat(125) + ".txt");
  assert.ok(utf8Length(long) <= 255 && long.endsWith(" (2).txt"));
  assert.equal(publishNameIssue(long), "");
});
