import test from "node:test";
import assert from "node:assert/strict";
import {
  PERMS, allPerms, editPairingPermission, pairingChoices, pairingDecision, pairingRequest,
  pairingSelected, pairingSummary, reviewPairingRequest, togglePairingChoice,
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

test("review suggests only supported incoming access and preserves every combination of saved grants", () => {
  const savedChoices = [null, ...Array.from({ length: 2 ** keys.length }, (_, mask) => Object.freeze(grants(mask)))];
  for (const request of requests()) {
    for (const supported of [true, false]) {
      const incoming = allPerms({
        control: request.control || (request.shared_pointer && supported),
        clip_write: request.clipboard, files_receive: request.files,
      });
      for (const saved of savedChoices) {
        const d = start(false, saved);
        assert.ok(d.waiting);
        reviewPairingRequest(d, request, supported);
        assert.ok(!d.waiting && !d.make);
        assert.deepEqual(d.perms, saved ?? incoming);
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
        if (choice === "none") {
          assert.ok(pairingSelected(next, "none"));
        } else {
          for (const reverse of ["clip_write", "files_receive", "broadcast"]) {
            assert.equal(next.perms[reverse], d.perms[reverse]);
          }
        }
        queue.push(next);
      }
      for (const permission of [...keys, "make_controller"]) {
        const next = { ...d, perms: { ...d.perms } };
        editPairingPermission(next, permission, !(permission === "make_controller" ? d.make : d.perms[permission]));
        queue.push(next);
      }
    }
  }
});
