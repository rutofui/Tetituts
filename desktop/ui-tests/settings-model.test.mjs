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
    edit(field, value, savingKey = null) {
      values[field] = value;
      draft.edit(field, savingKey);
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
  assert.deepEqual(draft.prepare("chord").patch, { chord: { before: settings.chord, after } });
  draft.rebase("chord");
  assert.deepEqual(draft.prepare("chord").patch, { chord: { before: external, after } });
  draft.discard("chord");
  assert.equal(draft.edited("chord"), false);
  assert.deepEqual(draft.effective().chord, external);
});

test("a save acknowledgement rebases typing during IPC without overwriting a newer revision", () => {
  const { draft, edit } = editor();
  edit("name", "Study");
  const save = draft.prepare("name");
  assert.equal(save.superseded(), false);
  edit("name", "Study upstairs", "name");
  assert.equal(save.superseded(), true);
  assert.equal(draft.observe({ ...settings, name: "External" }, 8, "name"), true);
  assert.equal(save.accept({ settings: { ...settings, name: "Study" }, settings_rev: 7 }), 7);
  assert.equal(draft.effective().name, "External");
  assert.deepEqual(draft.prepare("name").patch.name, { before: "Study", after: "Study upstairs" });
  assert.equal(draft.observe(settings, 6), false);
  assert.equal(draft.observe(settings), false);
});

test("an acknowledged value is pinned per control until the matching revision", () => {
  const { draft, edit } = editor();
  edit("port", "024990");
  const save = draft.prepare("port");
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
  for (const key of ["port", "name", "exp_ble"]) assert.equal(draft.edited(key), false, key);
  assert.equal(draft.touched("name"), true);
  edit("receive_dir", "/home/incoming ");
  assert.deepEqual(draft.prepare("receive_dir").patch, {
    receive_dir: { before: settings.receive_dir, after: "/home/incoming " },
  });
  assert.equal(draft.effective().experimental.ble, false);
});

test("one save carries only its own setting and leaves the other edits alone", () => {
  const { draft, edit } = editor();
  edit("name", "Upstairs");
  edit("receive_dir", "/home/other");
  const save = draft.prepare("name");
  assert.deepEqual(save.patch, { name: { before: "Office", after: "Upstairs" } });
  edit("port", "24833", "name");
  edit("port", "24832", "name");
  assert.equal(draft.touched("port"), false, "back to the saved port while another setting is written");
  const confirmed = { ...settings, name: "Upstairs" };
  save.accept({ settings: confirmed, settings_rev: 6 });
  assert.ok(!draft.edited("name") && draft.edited("receive_dir"));
  draft.observe({ ...confirmed, port: 26000 }, 7);
  edit("port", "26001");
  assert.deepEqual(draft.prepare("port").patch, { port: { before: 26000, after: 26001 } });
});

test("a value that is invalid elsewhere does not block another setting", () => {
  const { draft, edit } = editor();
  edit("name", " ");
  assert.match(draft.prepare("name").error, /name/);
  edit("exp_ble", true);
  assert.deepEqual(draft.prepare("exp_ble").patch, { exp_ble: { before: false, after: true } });
});

test("state confirmation compares the complete shortcut, not just the edited checkbox", () => {
  const { draft, edit } = editor();
  edit("chord_shift", true);
  const request = draft.prepare("chord");
  assert.equal(request.confirmed(), null);
  draft.observe({ ...settings, chord: { ...settings.chord, shift: true, key: "KeyB" } }, 6, "chord");
  assert.equal(request.confirmed(), null);
  const saved = { ...settings, chord: { shift: true, key: "Escape", alt: false, meta: false, ctrl: true } };
  draft.observe(saved, 7, "chord");
  assert.deepEqual(request.confirmed(), { settings: saved, settings_rev: 7 });
  request.accept(request.confirmed());
  assert.equal(draft.edited("chord"), false);
});

test("state confirmation needs explicit flags and the exact selected folder", () => {
  const { draft, edit } = editor();
  draft.observe({ ...settings, experimental: { ble: true } }, 6);
  edit("exp_ble", false);
  const flag = draft.prepare("exp_ble");
  draft.observe({ ...settings, experimental: {} }, 7, "exp_ble");
  assert.equal(flag.confirmed(), null);
  draft.observe(settings, 8, "exp_ble");
  assert.equal(flag.confirmed().settings_rev, 8);

  const { draft: other, edit: change } = editor();
  change("receive_dir", "/home/incoming ");
  const folder = other.prepare("receive_dir");
  other.observe(settings, 8, "receive_dir");
  assert.equal(folder.confirmed(), null);
  other.observe({ ...settings, receive_dir: "/home/incoming " }, 9, "receive_dir");
  assert.equal(folder.confirmed().settings_rev, 9);
});

test("state confirmation does not infer a write from an unknown or superseded revision", () => {
  const typed = { name: "Den" };
  const draft = createSettingsDraft(f => typed[f]);
  draft.observe(settings);
  draft.edit("name");
  const unknown = draft.prepare("name");
  draft.observe({ ...settings, name: "Den" }, 5, "name");
  assert.equal(unknown.confirmed(), null);

  const { draft: other, edit } = editor();
  edit("name", "Suite");
  other.prepare("name").accept({ settings_rev: 8 });
  edit("name", "Den");
  const pending = other.prepare("name");
  other.observe({ ...settings, name: "Den" }, 7, "name");
  assert.equal(pending.confirmed(), null);
  other.observe({ ...settings, name: "Den" }, 9, "name");
  assert.equal(pending.confirmed().settings_rev, 9);
});
