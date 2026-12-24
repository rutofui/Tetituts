import test from "node:test";
import assert from "node:assert/strict";
import { createSettingsDraft } from "../ui/lib/settings.js";

const settings = Object.freeze({
  name: "Office", port: 24832, receive_dir: "/home/incoming",
  chord: Object.freeze({ key: "Escape", ctrl: true, shift: false, alt: false, meta: false }),
  experimental: Object.freeze({ ble: false }),
});

function editor(enabled) {
  const values = {};
  const draft = createSettingsDraft(field => values[field], enabled);
  draft.observe(settings, 5);
  return {
    draft,
    edit(field, value, saving = false) {
      values[field] = value;
      draft.edit(field, saving);
    },
  };
}

test("the draft groups chord controls and preserves the value at the first edit", () => {
  const { draft, edit } = editor();
  edit("chord_key", "KeyA");
  edit("chord_shift", true);
  const external = { ...settings.chord, ctrl: false, alt: true };
  draft.observe({ ...settings, chord: external }, 6);
  const after = { ...external, key: "KeyA", shift: true };
  assert.deepEqual(draft.prepare().patch, { chord: { before: settings.chord, after } });
  draft.rebase();
  assert.deepEqual(draft.prepare().patch, { chord: { before: external, after } });
  draft.discard();
  assert.equal(draft.hasChanges(), false);
  assert.deepEqual(draft.effective().chord, external);
});

test("a save acknowledgement rebases typing during IPC without overwriting a newer revision", () => {
  const { draft, edit } = editor();
  edit("name", "Study");
  const save = draft.prepare();
  edit("name", "Study upstairs", true);
  assert.equal(draft.observe({ ...settings, name: "External" }, 8, true), true);
  assert.equal(save.accept({ settings: { ...settings, name: "Study" }, settings_rev: 7 }), 7);
  assert.equal(draft.effective().name, "External");
  assert.deepEqual(draft.prepare().patch.name, { before: "Study", after: "Study upstairs" });
  assert.equal(draft.observe(settings, 6), false);
  assert.equal(draft.observe(settings), false);
});

test("an acknowledged value is pinned per control until the matching revision", () => {
  const { draft, edit } = editor();
  edit("port", "024990");
  const save = draft.prepare();
  assert.deepEqual(save.patch.port, { before: 24832, after: 24990 });
  save.accept({ settings_rev: 7 });
  draft.observe({ ...settings, name: "Study" }, 6);
  assert.equal(draft.effective().name, "Study");
  assert.equal(draft.effective().port, 24990);
  draft.observe({ ...settings, port: 24991 }, 7);
  assert.equal(draft.effective().port, 24991);
});

test("normalization preserves exact folder paths and ignores disabled integrations", () => {
  const { draft, edit } = editor(field => field !== "exp_ble");
  edit("port", "024832");
  edit("name", "Office ");
  edit("exp_ble", true);
  assert.equal(draft.hasChanges(), false);
  assert.equal(draft.touched("name"), true);
  edit("receive_dir", "/home/incoming ");
  assert.deepEqual(draft.prepare().patch, {
    receive_dir: { before: settings.receive_dir, after: "/home/incoming " },
  });
  assert.equal(draft.effective().experimental.ble, false);
});

test("reverting a second control during Save clears its original value", () => {
  const { draft, edit } = editor();
  edit("name", "Upstairs");
  const save = draft.prepare();
  edit("port", "24833", true);
  edit("port", "24832", true);
  const confirmed = { ...settings, name: "Upstairs" };
  save.accept({settings: confirmed, settings_rev: 6});
  assert.equal(draft.touched("port"), false);
  draft.observe({ ...confirmed, port: 26000 }, 7);
  edit("port", "26001");
  assert.deepEqual(draft.prepare().patch.port, {before: 26000, after: 26001});
});

test("state confirmation compares the complete shortcut, not just the edited checkbox", () => {
  const { draft, edit } = editor();
  edit("chord_shift", true);
  const request = draft.prepare();
  assert.equal(request.confirmed(), null);
  draft.observe({ ...settings, chord: { ...settings.chord, shift: true, key: "KeyB" } }, 6, true);
  assert.equal(request.confirmed(), null);
  const saved = { ...settings, chord: { shift: true, key: "Escape", alt: false, meta: false, ctrl: true } };
  draft.observe(saved, 7, true);
  assert.deepEqual(request.confirmed(), { settings: saved, settings_rev: 7 });
  request.accept(request.confirmed());
  assert.equal(draft.hasChanges(), false);
});

test("state confirmation needs explicit flags and the exact selected folder", () => {
  const { draft, edit } = editor();
  draft.observe({ ...settings, experimental: { ble: true } }, 6);
  edit("exp_ble", false);
  edit("receive_dir", "/home/incoming ");
  const request = draft.prepare();
  const saved = { ...settings, receive_dir: "/home/incoming " };
  draft.observe({ ...saved, experimental: {} }, 7, true);
  assert.equal(request.confirmed(), null);
  draft.observe(settings, 8, true);
  assert.equal(request.confirmed(), null);
  draft.observe(saved, 9, true);
  assert.equal(request.confirmed().settings_rev, 9);
});

test("state confirmation does not infer a write from an unknown or superseded revision", () => {
  const typed = { name: "Den" };
  const draft = createSettingsDraft(f => typed[f]);
  draft.observe(settings);
  draft.edit("name");
  const unknown = draft.prepare();
  draft.observe({ ...settings, name: "Den" }, 5, true);
  assert.equal(unknown.confirmed(), null);

  const { draft: other, edit } = editor();
  edit("name", "Suite");
  other.prepare().accept({ settings_rev: 8 });
  edit("name", "Den");
  const pending = other.prepare();
  other.observe({ ...settings, name: "Den" }, 7, true);
  assert.equal(pending.confirmed(), null);
  other.observe({ ...settings, name: "Den" }, 9, true);
  assert.equal(pending.confirmed().settings_rev, 9);
});
