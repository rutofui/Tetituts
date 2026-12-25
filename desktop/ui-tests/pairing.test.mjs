import test from "node:test";
import assert from "node:assert/strict";
import {
  PERMS, editPairingPermission, pairingBothWays, pairingChoices, pairingDecision, pairingRequest,
  pairingRequested, pairingSelected, pairingSummary, reviewPairingRequest, togglePairingBothWays, togglePairingChoice,
} from "../ui/lib/pairing.js";

const fingerprint = "a".repeat(64);
const keys = PERMS.map(([key]) => key);
const grants = mask => Object.fromEntries(keys.map((key, i) => [key, !!(mask & (1 << i))]));
const start = (initiator, saved) => pairingDecision(
  { name: "Office PC", fingerprint, initiator, supports_requests: true },
  { peers: saved ? [{ id: fingerprint, my_perms: saved }] : [] },
);

function* requests() {
  for (const mode of ["none", "control", "shared"]) {
    for (const clipboard of [true, false]) {
      for (const files of [true, false]) {
        yield { control: mode === "control", shared_pointer: mode === "shared", clipboard, files };
      }
    }
  }
}

test("a review selects nothing by itself and preserves every combination of saved grants", () => {
  const savedChoices = [null, ...Array.from({ length: 2 ** keys.length }, (_, mask) => Object.freeze(grants(mask)))];
  for (const request of requests()) {
    for (const supported of [true, false]) {
      const asked = { control: request.control, text: request.clipboard, files: request.files,
        shared: request.shared_pointer && supported };
      for (const saved of savedChoices) {
        const d = start(false, saved);
        assert.ok(d.waiting);
        reviewPairingRequest(d, request, supported);
        assert.ok(!d.waiting && !d.make);
        assert.deepEqual(d.perms, saved ?? grants(0));
        for (const [key, value] of Object.entries(asked)) assert.equal(pairingRequested(d, key), value);
        if (!supported) assert.notEqual(d.mode, "shared");
        togglePairingChoice(d, "none", false);
        assert.deepEqual(d.perms, grants(0));
        assert.ok(pairingSelected(d, "none"));
      }
    }
  }
});

test("shortcuts and manual edits always disclose local grants and send a consistent feature request", () => {
  for (const controller of [true, false]) {
    // Visit each reachable combination once, including the reverse control
    // permission temporarily saved when switching to Shared pointer.
    const queue = [start(true, null)];
    const seen = new Set();
    for (const d of queue) {
      const key = JSON.stringify([d.mode, d.make, d.reverseControl, d.perms]);
      if (seen.has(key)) continue;
      seen.add(key);
      const request = pairingRequest(d);
      assert.deepEqual(request, {
        control: d.mode === "control", shared_pointer: d.mode === "shared",
        clipboard: d.perms.clip_read, files: d.perms.files_send,
        clipboard_return: d.perms.clip_read && d.perms.clip_write,
        files_return: d.perms.files_send && d.perms.files_receive,
      });
      if (request.control) assert.ok(controller || d.make);
      if (request.shared_pointer) assert.ok(d.perms.control && !d.make);
      const summary = pairingSummary(d);
      for (const [permission, label] of PERMS) {
        assert.equal(summary.includes(label(d.name) + "."), d.perms[permission]);
      }
      for (const [choice] of pairingChoices) {
        const next = { ...d, perms: { ...d.perms } };
        togglePairingChoice(next, choice, controller);
        // Deselecting a feature shown both ways ends both directions. A
        // reverse grant on its own is never touched by the other choices.
        for (const [reverse, own] of [["clip_write", "text"], ["files_receive", "files"], ["broadcast"]]) {
          const ended = own === choice && pairingBothWays(d, own);
          assert.equal(next.perms[reverse], !ended && d.perms[reverse]);
        }
        queue.push(next);
      }
      for (const choice of ["text", "files"]) {
        const next = { ...d, perms: { ...d.perms } };
        togglePairingBothWays(next, choice);
        assert.equal(pairingBothWays(next, choice), !pairingBothWays(d, choice));
        assert.ok(pairingSelected(next, choice), "one direction stays when the other ends");
        const other = choice === "text" ? "files" : "text";
        assert.equal(pairingBothWays(next, other), pairingBothWays(d, other));
        queue.push(next);
      }
      const without = { ...d, perms: { ...d.perms } };
      togglePairingChoice(without, "none", controller);
      assert.ok(pairingSelected(without, "none"));
      queue.push(without);
      for (const permission of [...keys, "make_controller"]) {
        const next = { ...d, perms: { ...d.perms } };
        editPairingPermission(next, permission, !(permission === "make_controller" ? d.make : d.perms[permission]));
        queue.push(next);
      }
    }
  }
});
