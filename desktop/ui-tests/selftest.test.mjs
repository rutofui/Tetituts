// Logika halaman `--self-test ui` (selftest.js) dengan DOM tiruan; backend = fixture dari "dev_fixtures" palsu.
import test from "node:test";
import assert from "node:assert/strict";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { UI_DIR, Element, createDocument, readRawFixtures, lib } from "./harness.mjs";

const href = (f) => pathToFileURL(path.join(UI_DIR, f)).href;

async function run({ breakPanel } = {}) {
  const ipc = await lib("ipc");
  const state = await lib("state");
  const raw = readRawFixtures();
  // "dev_fixtures" nyata diganti: useFake hanya setelah invoke pertama, jadi pasang fake sementara dengan handler itu.
  ipc.useFake({ state: raw.state, handlers: { dev_fixtures: () => raw } });
  state.reset();
  const { runUiSelfTest, buildReport, captureErrors } = await import(href("selftest.js"));
  const app = await import(href("app.js"));
  const doc = createDocument();
  const focused = [];
  Element.prototype.focus = function () { focused.push(this); doc.activeElement = this; };
  const cap = captureErrors({ console: { error() {} } });
  try {
    if (breakPanel) cap.errors.push("console.error: boom");
    const actions = await runUiSelfTest({ doc, app, errors: cap.errors });
    return { actions, report: buildReport(actions, cap.errors), focused };
  } finally { delete Element.prototype.focus; state.reset(); }
}

test("selftest ui: semua aksi pass, laporan K-LAPORAN", async () => {
  const { actions, report } = await run();
  const bad = actions.filter((a) => a.status !== "pass");
  assert.deepEqual(bad, []);
  const names = actions.map((a) => a.name);
  for (const n of ["fixtures", "shell-start", "state-snapshot", "mount:devices", "mount:settings", "nav:connect", "event:event_transfer",
    "transfer-edit-rename", "pairing-prompt-from-connect", "pairing-review", "pairing-confirm-permissions", "pairing-repeat-review",
    "pairing-after-approval", "pairing-retry-after-close", "same-name-permission-and-address-shortcuts",
    "file-offer-expiry", "pairing-decision-after-timeout", "pairing-retry-from-devices", "console-errors"]) {
    assert.ok(names.includes(n), n);
  }
  assert.equal(report.version, 1);
  assert.equal(report.mode, "ui");
  assert.ok(actions.every((a) => ["pass", "fail", "skip"].includes(a.status) && typeof a.name === "string" && typeof a.detail === "string"));
});

test("selftest ui: galat konsol (mis. dari panel) menggagalkan aksi console-errors", async () => {
  const { actions } = await run({ breakPanel: true });
  const last = actions.at(-1);
  assert.equal(last.name, "console-errors");
  assert.equal(last.status, "fail");
});

test("selftest ui: dev_fixtures gagal -> fail dan berhenti", async () => {
  const ipc = await lib("ipc");
  ipc.useFake({ handlers: { dev_fixtures: () => { throw new Error("tak ada"); } } });
  const { runUiSelfTest } = await import(href("selftest.js"));
  const actions = await runUiSelfTest({ doc: createDocument(), app: await import(href("app.js")), errors: [] });
  assert.equal(actions.length, 1);
  assert.equal(actions[0].status, "fail");
});

test("captureErrors menangkap console.error dan event error/unhandledrejection", async () => {
  const { captureErrors } = await import(href("selftest.js"));
  const ls = {};
  const win = { console: { error() {} }, addEventListener: (t, f) => { ls[t] = f; }, removeEventListener() {} };
  const cap = captureErrors(win);
  win.console.error("a", { b: 1 });
  ls.error({ message: "m" });
  ls.unhandledrejection({ reason: new Error("r") });
  assert.equal(cap.errors.length, 3);
  assert.match(cap.errors[0], /a \{"b":1\}/);
  cap.stop();
});
