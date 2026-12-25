import test from "node:test";
import assert from "node:assert/strict";
import { lib, mountPanel, readRawFixtures } from "./harness.mjs";

const names = n => Array.from({ length: n }, (_, i) => `file-${i}.txt`);
const row = (root, key) => root.querySelector(`li[data-entry="${key}"]`);
const disabled = el => el.getAttribute("aria-disabled") === "true";
function enter(el, query) {
  el.value = query;
  el.dispatch("input");
}
async function open(t, transfer) {
  const raw = readRawFixtures();
  const calls = [];
  const ipc = { ...await lib("ipc"), invoke: async (cmd, args) => { calls.push({ cmd, ...args }); } };
  const m = await mountPanel("transfer", { raw, ctx: { ipc } });
  t.after(() => m.panel.unmount());
  const s = structuredClone(raw.state);
  const tr = { ...s.transfers[0], direction: "receive", ...transfer };
  s.transfers = [tr];
  m.panel.update(s);
  const fk = key => m.root.querySelector(`[data-fk="t:${tr.offer}|${key}"]`);
  return { ...m, s, tr, fk, calls };
}

test("offer search covers every page without changing what Accept reviews", async t => {
  const entries = names(97).map((path, index) => [path, index + 1]);
  entries[96] = ["résumé-東京.txt", 1234];
  const review = { token: "17", entries };
  const { root, fk, calls } = await open(t, { state: { type: "offered" }, review });
  const list = root.querySelector("ol");
  assert.ok(list.children.length <= 25);
  fk("offer|next").click();
  assert.equal(list.children[0].querySelector("bdi").textContent, "file-25.txt");
  enter(fk("offer|filter"), "RE\u0301SUME\u0301");
  assert.equal(list.children.length, 1);
  assert.equal(list.children[0].querySelector("bdi").textContent, "résumé-東京.txt");
  assert.ok(disabled(fk("offer|next")));
  fk("accept").click();
  assert.equal(calls.filter(c => c.cmd === "transfer_answer").length, 1);
  assert.equal(entries.length, 97);
});

test("conflict decisions and unconfirmed edits survive paging, filtering and an IPC snapshot", async t => {
  const entries = names(89);
  const { root, panel, s, fk, calls } = await open(t, { state: { type: "conflict", entries } });
  assert.ok(root.querySelector("[data-conflicts]").children.length <= 10);
  const stale = fk("skip|file-0.txt");
  const fileId = stale.getAttribute("aria-describedby");
  assert.equal(root.querySelector(`[id="${fileId}"]`).textContent, "file-0.txt");
  enter(fk("name|file-0.txt"), "café.txt");
  fk("conflicts|next").click();
  stale.click();
  assert.equal(row(root, "file-0.txt"), null);
  const newId = fk("skip|file-8.txt").getAttribute("aria-describedby");
  assert.equal(root.querySelector(`[id="${newId}"]`).textContent, "file-8.txt");
  enter(fk("conflicts|filter"), "file-88.");
  fk("retry|file-88.txt").click();
  panel.update(structuredClone(s));
  assert.equal(fk("conflicts|filter").value, "file-88.");
  assert.equal(fk("retry|file-88.txt").getAttribute("aria-pressed"), "true");
  fk("unresolved").click();
  assert.equal(fk("name|file-0.txt").value, "café.txt");
  assert.equal(fk("skip|file-0.txt").getAttribute("aria-pressed"), "false");
  fk("rename|file-0.txt").click();
  fk("skip-all").click();
  assert.equal(fk("rename|file-0.txt").getAttribute("aria-pressed"), "true");
  assert.ok(!disabled(fk("apply")));
  const field = fk("name|file-1.txt");
  field.value = "unconfirmed.txt"; // WebView changed the value without firing input
  fk("conflicts|next").click();
  assert.ok(disabled(fk("apply")));
  fk("apply").click();
  assert.equal(calls.filter(c => c.cmd === "transfer_resolve").length, 0);
  fk("unresolved").click();
  assert.equal(fk("name|file-1.txt").value, "unconfirmed.txt");
  fk("rename|file-1.txt").click();
  fk("apply").click();
  const decisions = calls.filter(c => c.cmd === "transfer_resolve");
  assert.equal(decisions.length, 1);
  assert.deepEqual(decisions[0].actions.map(a => a.entry), entries);
  assert.deepEqual(decisions[0].actions[0].action, { type: "rename", name: "café.txt" });
  assert.deepEqual(decisions[0].actions[1].action, { type: "rename", name: "unconfirmed.txt" });
  assert.equal(decisions[0].actions[2].action.type, "skip");
  assert.equal(decisions[0].actions[88].action.type, "retry");
});

test("results find both original and saved names and isolate unsuccessful items across pages", async t => {
  const entries = names(100).map(entry => ({ entry, outcome: { type: "published" } }));
  entries[97].outcome = { type: "failed" };
  entries[98].outcome = { type: "skipped" };
  entries[99].outcome.renamed = "Résumé.txt";
  const { fk, root, calls } = await open(t, { state: { type: "done", entries }, can_reveal: true });
  const list = () => root.querySelector("[data-results]");
  assert.equal(list().children.length, 25);
  fk("results|next").click();
  assert.equal(list().children[0].getAttribute("data-entry"), "file-25.txt");
  enter(fk("results|filter"), "re\u0301sume\u0301");
  assert.equal(list().children.length, 1);
  assert.equal(list().children[0].querySelector("span").textContent, "file-99.txt: Saved as Résumé.txt");
  const locate = list().querySelector("[data-show-entry]");
  assert.equal(locate.textContent, "Show in folder");
  assert.equal(locate.getAttribute("aria-label"), "Show in folder · Résumé.txt");
  enter(fk("results|filter"), "file-99.");
  assert.equal(list().children.length, 1);
  enter(fk("results|filter"), "missing");
  assert.equal(list().children.length, 0);
  assert.ok(disabled(fk("results|next")));
  fk("results|unsaved").click();
  assert.deepEqual(list().children.map(e => e.getAttribute("data-outcome")), ["failed", "skipped"]);
  fk("reveal").click();
  assert.equal(calls.filter(c => c.cmd === "transfer_reveal").length, 1);
  assert.equal(list().children.length, 2);
});

test("unfinished names are searchable after an interruption and never gain saved-file actions", async t => {
  const entries = names(9998).map(entry => ({ entry, outcome: { type: "published" } }));
  entries[0].outcome.renamed = "final.txt";
  entries[1].outcome = { type: "skipped" };
  const unfinished = ["Résumé", "notes.txt"];
  const { root, fk, calls } = await open(t, {
    state: { type: "failed", why: "no_space" },
    partial: { total: 10000, entries, unfinished },
    can_reveal: true, can_drag: true,
  });
  const list = () => root.querySelector("[data-results]");
  assert.equal(list().children.length, 25);
  assert.match(root.querySelector("[data-status]").textContent, /Saved 9997 of 10000 items.*remaining 2 items/);
  fk("results|unsaved").click();
  assert.deepEqual(list().children.map(e => e.getAttribute("data-outcome")), ["skipped", "unfinished", "unfinished"]);
  enter(fk("results|filter"), "re\u0301sume\u0301");
  assert.equal(list().children.length, 1);
  assert.equal(list().children[0].textContent, "Résumé: Not saved");
  assert.equal(list().querySelector("button"), null);
  assert.equal(calls.length, 0);
});

test("maximum-size batches keep bounded DOM, scroll and choices when partial results arrive", async t => {
  const entries = names(10000);
  const { root, panel, s, tr, fk, calls } = await open(t, { state: { type: "conflict", entries } });
  const list = () => root.querySelector("[data-conflicts]");
  assert.equal(list().children.length, 8);
  list().scrollTop = 216;
  fk("retry|file-3.txt").click();
  assert.equal(list().scrollTop, 216);
  fk("conflicts|next").click();
  assert.equal(list().scrollTop, 0);
  enter(fk("conflicts|filter"), "file-9999.");
  const draft = fk("name|file-9999.txt");
  enter(draft, "آخر.txt");
  draft.dispatch("keydown", { key: "Enter", isComposing: true });
  assert.equal(fk("rename|file-9999.txt").getAttribute("aria-pressed"), "false");
  draft.dispatch("keydown", { key: "Enter" });
  tr.partial = { total: 10000, entries: entries.slice(0, 2).map(entry => ({ entry, outcome: { type: "published" } })) };
  tr.state = { type: "conflict", entries: entries.slice(2) };
  panel.update(s);
  assert.equal(fk("name|file-9999.txt").value, "آخر.txt");
  fk("skip-all").click();
  fk("apply").click();
  const actions = calls.find(c => c.cmd === "transfer_resolve").actions;
  assert.equal(actions.length, 9998);
  assert.equal(actions[1].action.type, "retry");
  assert.equal(actions.at(-1).action.name, "آخر.txt");
  assert.equal(root.querySelectorAll("li[data-entry]").length, 3);
  tr.state = { type: "done", entries: entries.map(entry => ({ entry, outcome: { type: "published" } })) };
  panel.update(s);
  assert.equal(root.querySelectorAll("li[data-entry]").length, 25);
  enter(fk("results|filter"), "file-9999.");
  assert.equal(root.querySelectorAll("li[data-entry]").length, 1);
});

test("a reused offer ID cannot expose the old recipient's draft or choices", async t => {
  const { root, fk, panel, s, tr } = await open(t, { state: { type: "conflict", entries: names(31) } });
  enter(fk("conflicts|filter"), "file-0.");
  enter(fk("name|file-0.txt"), "private.txt");
  fk("rename|file-0.txt").click();
  const stale = fk("skip-all");
  tr.counterparty = "e".repeat(64);
  panel.update(s);
  stale.click();
  assert.equal(fk("conflicts|filter").value, "");
  assert.equal(fk("name|file-0.txt").value, "");
  assert.equal(fk("rename|file-0.txt").getAttribute("aria-pressed"), "false");
  assert.ok(disabled(fk("apply")));
  assert.match(root.querySelector("[data-remaining]").textContent, /31 of 31/);
});

test("bulk changes leave hidden drafts for review and undo keeps subsequent decisions", async t => {
  const { root, fk, panel, s } = await open(t, { state: { type: "conflict", entries: names(57) } });
  enter(fk("name|file-0.txt"), "not-yet-confirmed.txt");
  fk("retry|file-1.txt").click();
  fk("conflicts|next").click();
  fk("skip-all").click();
  assert.ok(disabled(fk("apply")), "a bulk action must not decide a hidden draft");
  assert.match(root.querySelector("[data-remaining]").textContent, /1 of 57/);
  assert.ok(disabled(fk("retry-all")));
  fk("retry|file-9.txt").click();
  panel.update(structuredClone(s));
  fk("undo-bulk").click();
  assert.equal(fk("undo-bulk"), null);
  assert.equal(fk("retry|file-9.txt").getAttribute("aria-pressed"), "true");
  assert.equal(fk("skip|file-8.txt").getAttribute("aria-pressed"), "false");
  fk("unresolved").click();
  assert.equal(fk("name|file-0.txt").value, "not-yet-confirmed.txt");
  assert.equal(fk("retry|file-1.txt").getAttribute("aria-pressed"), "true");
  fk("rename|file-0.txt").click();
  fk("skip-all").click();
  assert.ok(!disabled(fk("apply")));
  fk("apply").click();
  assert.equal(fk("undo-bulk"), null);
});

test("undoing a bulk choice restores prior actions without overwriting a later edit", async t => {
  const { fk } = await open(t, { state: { type: "conflict", entries: names(3) } });
  enter(fk("name|file-0.txt"), "new.txt");
  fk("rename|file-0.txt").click();
  fk("retry|file-2.txt").click();
  fk("skip-all").click();
  const undo = fk("undo-bulk");
  assert.ok(undo);
  enter(fk("name|file-2.txt"), "later.txt");
  undo.click();
  assert.equal(fk("rename|file-0.txt").getAttribute("aria-pressed"), "true");
  assert.equal(fk("retry|file-2.txt").getAttribute("aria-pressed"), "false");
  assert.equal(fk("name|file-2.txt").value, "later.txt");
  assert.ok(disabled(fk("apply")));
});

test("a long review shows totals and Apply before the list, with invalid names identified at the input", async t => {
  const { root, fk } = await open(t, { state: { type: "conflict", entries: names(37) } });
  const card = root.querySelector("[data-transfer]");
  const list = root.querySelector("[data-conflicts]");
  const indexOf = el => card.children.findIndex(child => child.contains(el));
  assert.ok(indexOf(fk("apply")) >= 0 && indexOf(fk("apply")) < indexOf(list));
  enter(fk("name|file-0.txt"), "NUL.txt");
  fk("rename|file-0.txt").click();
  const input = fk("name|file-0.txt");
  assert.equal(input.getAttribute("aria-invalid"), "true");
  const hint = row(root, "file-0.txt").querySelector("[data-choice]");
  assert.equal(hint.getAttribute("id"), input.getAttribute("aria-describedby"));
  assert.match(hint.textContent, /valid new name/);
  fk("conflicts|next").click();
  fk("conflicts|previous").click();
  assert.equal(fk("name|file-0.txt").getAttribute("aria-invalid"), "true");
  enter(fk("name|file-0.txt"), "japan.txt");
  assert.equal(fk("name|file-0.txt").getAttribute("aria-invalid"), null);
  fk("rename|file-0.txt").click();
  fk("retry|file-1.txt").click();
  fk("skip-all").click();
  const summary = root.querySelector("[data-remaining]");
  assert.equal(fk("apply").getAttribute("aria-describedby"), summary.getAttribute("id"));
  assert.match(summary.textContent, /Rename 1 · Same name 1 · Skip 35/);
  assert.equal(fk("unresolved").hidden, true);
  enter(fk("name|file-1.txt"), "other.txt");
  assert.ok(!fk("unresolved").hidden && disabled(fk("apply")));
});

test("Keep both resolves every conflict in two actions, without reusing a name or replacing a file", async t => {
  const entries = [...names(18), "report (2).pdf", "report.pdf"];
  const { root, fk, calls } = await open(t, { state: { type: "conflict", entries } });
  fk("keep-all").click();
  assert.match(root.querySelector("[data-remaining]").textContent, /^Keep both 20$/);
  assert.equal(fk("name|file-0.txt").value, "file-0 (2).txt");
  assert.equal(fk("keep|file-0.txt").getAttribute("aria-pressed"), "true");
  assert.equal(fk("rename|file-0.txt").getAttribute("aria-pressed"), "false");
  fk("apply").click();
  const [{ actions }] = calls.filter(c => c.cmd === "transfer_resolve");
  assert.deepEqual(actions.map(a => a.entry), entries);
  assert.ok(actions.every(a => a.action.type === "rename"));
  const saved = actions.map(a => a.action.name);
  assert.equal(new Set(saved).size, entries.length);
  assert.ok(saved.every(name => !entries.includes(name)));
  assert.deepEqual(saved.slice(-2), ["report (3).pdf", "report (4).pdf"]);
});

test("Keep both skips a suggestion the destination rejected and Undo restores typed names", async t => {
  const { root, panel, s, fk, calls } = await open(t, { state: { type: "conflict", entries: ["a.txt", "b.txt"] } });
  const input = fk("name|a.txt");
  enter(input, "typed.txt");
  fk("rename|a.txt").click();
  fk("keep-all").click();
  assert.equal(fk("name|a.txt").value, "a (2).txt");
  fk("undo-bulk").click();
  assert.equal(fk("name|a.txt").value, "typed.txt");
  assert.equal(fk("rename|a.txt").getAttribute("aria-pressed"), "true");
  assert.equal(fk("name|b.txt").value, "");
  fk("keep|a.txt").click();
  fk("skip|b.txt").click();
  fk("apply").click();
  const sent = calls.filter(c => c.cmd === "transfer_resolve");
  assert.deepEqual(sent[0].actions, [
    { entry: "a.txt", action: { type: "rename", name: "a (2).txt" } },
    { entry: "b.txt", action: { type: "skip" } },
  ]);
  // The suggested name was also taken. The engine reports the same entry again.
  const publishing = structuredClone(s);
  publishing.transfers[0].state = { type: "verified" };
  panel.update(publishing);
  const again = structuredClone(s);
  again.transfers[0].state = { type: "conflict", entries: ["a.txt"] };
  panel.update(again);
  fk("keep|a.txt").click();
  assert.equal(fk("name|a.txt").value, "a (3).txt");
  assert.match(root.querySelector('[data-entry="a.txt"]').querySelector("[data-choice]").textContent, /rename to a \(3\)\.txt/);
});
