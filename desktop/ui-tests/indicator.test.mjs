import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { UI_DIR, FIXTURES_DIR, Element } from "./harness.mjs";

const { describe, chordLabel, mount } = await import(pathToFileURL(path.join(UI_DIR, "indicator.js")).href);
const ipc = await import(pathToFileURL(path.join(UI_DIR, "lib", "ipc.js")).href);
const raw = JSON.parse(fs.readFileSync(path.join(FIXTURES_DIR, "app_state.json"), "utf8"));
const MAC = "2222222222222222222222222222222222222222222222222222222222222222";
const PC = "3333333333333333333333333333333333333333333333333333333333333333";
const base = { ...raw, controlled_by: null, focus: { mode: "local" } };

test("controlled: nama pengendali, tombol Ambil alih, pintasan dari chord", () => {
  const v = describe({ ...base, controlled_by: { peer: MAC, broadcast: false } });
  assert.equal(v.kind, "controlled");
  assert.equal(v.text, "Dikendalikan oleh Mac Mini");
  assert.equal(v.canTakeOver, true);
  assert.match(v.hint, /Ctrl\+Alt\+Shift\+Esc/);
  assert.match(describe({ ...base, controlled_by: { peer: MAC, broadcast: false } }, true).hint, /Option/);
});

test("controlling: nama tujuan dan cara kembali, tanpa tombol", () => {
  const remote = { ...base, focus: { mode: "remote", peer: PC } };
  const routes = [
    { from: [PC, "1"], to: ["self", "1"], side: "right" },
    { from: [PC, "2"], to: ["self", "2"], side: "right" },
    { from: ["self", "1"], to: [PC, "1"], side: "left" },
    { from: [MAC, "1"], to: ["self", "1"], side: "top" },
    { from: [PC, "1"], to: [MAC, "1"], side: "bottom" },
  ];
  const v = describe({ ...remote, layout: { routes } });
  assert.deepEqual([v.kind, v.text, v.canTakeOver], ["controlling", "Mengendalikan PC Kantor", false]);
  assert.equal(v.hint, "Kembali lewat tepi kanan layar tujuan");
  assert.equal(describe({ ...remote, layout: { routes: routes.slice(2) } }, true).hint,
    "Kembali ke komputer ini dengan Ctrl+Option+Shift+Esc");
  const bc = describe({ ...base, focus: { mode: "broadcast", members: [{}, {}] } });
  assert.equal(bc.text, "Mengendalikan 2 perangkat");
  assert.match(bc.hint, /^Kembali dengan Ctrl\+Alt\+Shift\+Esc/);
});

test("none dan peer tak dikenal", () => {
  assert.equal(describe(base).kind, "none");
  assert.equal(describe(null).kind, "none");
  assert.equal(describe({ ...base, controlled_by: { peer: "ab", broadcast: false } }).text, "Dikendalikan oleh perangkat lain");
  assert.equal(chordLabel({ ctrl: true, key: "KeyA" }), "Ctrl+A");
  assert.equal(chordLabel({ alt: true, key: "ArrowLeft" }, true), "Option+Panah kiri");
});

test("mount: render dari app_state + event, tombol memanggil take_over", async () => {
  const doc = new Element("html");
  const text = doc.appendChild(new Element("div", doc));
  const btn = doc.appendChild(new Element("button", doc));
  const hint = doc.appendChild(new Element("span", doc));
  doc.getElementById = (id) => ({ text, hint, "take-over": btn })[id];
  ipc.useFake({ state: { ...base, controlled_by: { peer: MAC, broadcast: false } }, handlers: { take_over: () => null } });
  const stop = mount(doc);
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(text.textContent, "Dikendalikan oleh Mac Mini");
  assert.equal(btn.hidden, false);
  assert.match(hint.textContent, /^Pintasan ambil alih: /, "petunjuk pintasan terlihat, bukan tooltip");
  assert.equal(hint.hidden, false);
  btn.click();
  assert.ok(ipc.calls().some((c) => c.cmd === "take_over"));
  ipc.emit(ipc.EVENTS.state, base);
  assert.equal(text.textContent, "");
  assert.equal(btn.hidden, true);
  assert.equal(hint.hidden, true);
  stop();
  ipc.useReal();
});

test("mount: app_state yang lambat tidak menimpa event tetituts://state yang lebih baru", async () => {
  const doc = new Element("html");
  const text = doc.appendChild(new Element("div", doc));
  const btn = doc.appendChild(new Element("button", doc));
  const hint = doc.appendChild(new Element("span", doc));
  doc.getElementById = (id) => ({ text, hint, "take-over": btn })[id];
  ipc.useFake({
    state: base,
    handlers: { app_state: () => new Promise((r) => setTimeout(() => r(base), 20)) },
  });
  const stop = mount(doc);
  ipc.emit(ipc.EVENTS.state, { ...base, controlled_by: { peer: MAC, broadcast: false } });
  await new Promise((r) => setTimeout(r, 35));
  assert.equal(text.textContent, "Dikendalikan oleh Mac Mini");
  assert.equal(btn.hidden, false);
  stop();
  ipc.useReal();
});
