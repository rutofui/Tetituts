// In-app help (docs/troubleshooting.md) and the list of recent messages.
import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { UI_DIR, createDocument, lib, readRawFixtures, setupFake } from "./harness.mjs";
import { pathToFileURL } from "node:url";

const REPO = path.resolve(UI_DIR, "../..");
const read = file => fs.readFileSync(path.join(REPO, file), "utf8");
const GUIDE = read("docs/troubleshooting.md");
const { HELP, NOTICE_HELP, anchor, findHelp, parseHelp } = await lib("help");
const topics = parseHelp(GUIDE);

const files = (dir, ext) => fs.readdirSync(dir, { recursive: true }).map(String).filter(f => f.endsWith(ext)).map(f => path.join(dir, f));
const settle = () => new Promise(resolve => setTimeout(resolve, 0));

test("every Get help button opens a heading that exists", () => {
  for (const [name, id] of Object.entries(HELP)) assert.ok(findHelp(topics, id), `${name} → #${id}`);
  const used = files(UI_DIR, ".js").flatMap(f => [...fs.readFileSync(f, "utf8").matchAll(/(?:helpButton\([\w.]+, ctx, |withHelp\(\w+, )(.*?)[,)]/g)])
    .flatMap(m => [...m[1].matchAll(/"([a-z]+)"/g)].map(x => x[1])).filter(name => name !== "failed");
  assert.ok(used.length >= 8, `found ${used.length} buttons`);
  for (const name of used) assert.ok(Object.hasOwn(HELP, name), `unknown topic ${name}`);
});

// Every code that production Rust code can put in a notice, by name or by value.
function noticeCodes() {
  const sources = ["src", "desktop/src"].flatMap(dir => files(path.join(REPO, dir), ".rs"))
    .filter(file => !/[\\/](?:testkit|tests|bin)[\\/]|[\\/](?:it_\w+|\w*tests?|testkit)\.rs$/.test(file))
    .map(file => fs.readFileSync(file, "utf8").replaceAll("\r", "").split(/#\[cfg\(test\)\]\nmod /)[0]);
  const named = new Map(sources.flatMap(text => [...text.matchAll(/pub const (\w+): &str = "(\w+)"/g)].map(m => [m[1], m[2]])));
  const codes = new Set();
  for (const text of sources) {
    const places = [
      /\bnotice\(\s*(?:"(\w+)"|(?:\w+::)*([A-Z_]+)\b)/g, /Notice \{\s*code: (?:"(\w+)"|(?:\w+::)*([A-Z_]+)\b)/g,
      // Codes that a table or a condition chooses, and those kept until the window opens.
      /=>\s*(?:Some\()?\(\s*()(?:codes|notice)::([A-Z_]+),/g, /notices[^;]{0,120}?\.push\(\(\s*(?:"(\w+)"|([A-Z_]+))/g,
      /\bnotice\(\s*if [^{]*\{\s*"(\w+)"/g, /\bnotice\(\s*if [^{]*\{[^}]*\} else \{\s*"(\w+)"/g,
    ];
    for (const place of places) for (const [, value, name] of text.matchAll(place)) codes.add(value || (named.get(name) ?? name));
  }
  return codes;
}

test("every notice leads to help or to a screen of its own, and the log knows its code", () => {
  const codes = noticeCodes();
  for (const code of ["lease_berakhir", "bukan_pengendali", "transfer_queue_full", "edge_send", "edge_send_failed", "profile_layout", "ble"])
    assert.ok(codes.has(code), `${code} was not found in the source`);
  const app = read("desktop/ui/app.js");
  const log = read("src/engine/diagnostics.rs");
  for (const code of codes) {
    assert.ok(NOTICE_HELP[code] || app.includes(`"${code}"`), `${code} has no help`);
    assert.ok(log.includes(`"${code}",`), `the local log records ${code} as unknown`);
  }
  for (const [code, name] of Object.entries(NOTICE_HELP)) {
    assert.ok(Object.hasOwn(HELP, name), `${code} → ${name}`);
    assert.ok(codes.has(code), `${code} is never sent`);
  }
});

test("a failure notice opens its topic, also later from the list", async () => {
  const { doc, app, ipc, stop } = await startApp();
  try {
    const notice = doc.querySelector("[data-notice]");
    const help = () => notice.querySelector("[data-get-help]");
    app.ctx.notify("Saved.");
    assert.ok(!help(), "only failures offer help");
    ipc.emit(ipc.EVENTS.notice, { code: "tautan_macet", message: "Control ended because the connection stalled." });
    assert.equal(help().getAttribute("data-get-help"), "control");
    help().click();
    await settle(); await settle();
    assert.equal(sheet(doc).querySelector("h2").textContent, "Help");
    doc.querySelector("[data-messages]").click();
    assert.equal(sheet(doc).querySelectorAll("[data-get-help]").length, 1);
    // A screen that explains the failure itself stays the only destination.
    ipc.emit(ipc.EVENTS.notice, { code: "profile_layout", message: "The layout could not be read." });
    assert.ok(!help() && notice.querySelector('[data-action="notice-open"]'));
    // A file request at the screen edge opens Sharing. Without a request there is only help.
    ipc.emit(ipc.EVENTS.notice, { code: "edge_send", message: "Requested transfer of 1 item to Office PC." });
    assert.ok(!help());
    ipc.emit(ipc.EVENTS.notice, { code: "edge_send_failed", message: "Could not start this transfer." });
    assert.equal(help().getAttribute("data-get-help"), "edge");
  } finally { stop(); }
});

test("links to the guide and inside it have a target", () => {
  const inside = [...GUIDE.matchAll(/\]\(#([^)]+)\)/g)].map(m => m[1]);
  assert.ok(inside.length > 0);
  for (const id of inside) assert.ok(findHelp(topics, id), `#${id}`);
  for (const file of ["README.md", "CHANGELOG.md", "CONTRIBUTING.md", "docs/README.md", "docs/getting-started.md", "desktop/packaging/README.md"]) {
    for (const [, id] of read(file).matchAll(/troubleshooting\.md#([\w-]+)/g)) assert.ok(findHelp(topics, id), `${file} → #${id}`);
  }
});

test("the guide uses only what the in-app reader can show", () => {
  assert.equal(topics.length, new Set(topics.flatMap(t => [t.id, ...t.problems.map(p => p.id)]).filter(id => topics.some(t => t.id === id))).size);
  const ids = topics.flatMap(t => [t.id, ...t.problems.map(p => p.id)]);
  assert.deepEqual(ids.filter((id, i) => ids.indexOf(id) !== i), [], "duplicate headings");
  for (const line of GUIDE.split(/\r?\n/)) {
    assert.doesNotMatch(line, /^(\||>|```|\d+\. |\s+- |####|!\[|<)/, line.slice(0, 80));
  }
  for (const topic of topics) {
    for (const part of [topic, ...topic.problems]) {
      if (part !== topic || !topic.problems.length) assert.ok(part.blocks.length, `empty section: ${part.title}`);
    }
  }
  assert.equal(anchor("The other computer doesn’t appear"), "the-other-computer-doesnt-appear");
});

// A renamed button must not leave the guide pointing at nothing.
test("the guide names controls as the app does", () => {
  const app = [...files(UI_DIR, ".js"), path.join(UI_DIR, "index.html"), path.join(REPO, "desktop/src/tray.rs"), path.join(REPO, "desktop/src/cmd_peers.rs")]
    .map(f => fs.readFileSync(f, "utf8")).join("\n");
  // Names that belong to an operating system, a file manager or a keyboard.
  const elsewhere = new Set(["System Settings", "Privacy & Security", "Link to Mac or iPad", "Automation", "Finder", "Tetituts", "Extend", "Startup apps", "+",
    "Ctrl + Alt + Shift + Esc", "Ctrl + Option + Shift + Esc", "Esc", "Help", "Recent messages", "Tetituts QA", "Quit", "Next"]);
  const missing = [...GUIDE.matchAll(/\*\*(.+?)\*\*/g)].flatMap(m => m[1].split(" → "))
    .filter(name => !elsewhere.has(name) && !app.includes(name));
  assert.deepEqual([...new Set(missing)], []);
});

async function startApp() {
  const raw = readRawFixtures();
  raw.state.transfers = []; // A waiting offer announces itself at startup.
  const env = await setupFake(raw);
  const doc = createDocument();
  const body = doc.querySelector("body"), sidebar = doc.querySelector("[data-sidebar]");
  for (const name of ["data-messages", "data-help"]) {
    const b = doc.createElement("button");
    b.setAttribute(name, "");
    if (name === "data-messages") b.hidden = true;
    sidebar.append(b);
  }
  // The fake DOM has no focus. Track it the way a browser does.
  const proto = Object.getPrototypeOf(body);
  const focus = Object.getOwnPropertyDescriptor(proto, "focus");
  proto.focus = function () { doc.activeElement = this; };
  const { start } = await import(pathToFileURL(path.join(UI_DIR, "app.js")).href);
  const app = await start(doc);
  return { ...env, doc, app, stop() { app.stop(); if (focus) Object.defineProperty(proto, "focus", focus); else delete proto.focus; } };
}
const sheet = doc => doc.querySelector("[data-sheet]");

test("help opens at the topic, follows links and gives focus back", async () => {
  const { doc, app, stop } = await startApp();
  try {
    const entry = doc.querySelector("[data-help]");
    assert.ok(!sheet(doc));
    entry.focus();
    entry.click();
    await settle(); await settle();
    assert.equal(sheet(doc).querySelector("h2").textContent, "Help");
    assert.equal(entry.getAttribute("aria-expanded"), "true");
    assert.ok(doc.activeElement === sheet(doc).querySelector("h2"));
    sheet(doc).querySelector("[data-help-topic]").click();
    assert.equal(sheet(doc).querySelector("h2").textContent, "Connect two computers");
    assert.equal(sheet(doc).querySelector("[data-help-problem]").querySelector("summary").textContent, "No computers appear");
    const back = sheet(doc).querySelector('[data-action="sheet-back"]');
    assert.equal(back.hidden, false);
    back.click();
    await settle();
    assert.equal(doc.activeElement.getAttribute("data-help-topic"), "connect-two-computers");
    // Another view can change behind it without closing the instructions.
    app.show("settings");
    assert.ok(sheet(doc));
    let prevented = false;
    sheet(doc).dispatch("keydown", { key: "Escape", preventDefault() { prevented = true; }, stopPropagation() {} });
    assert.ok(prevented && !sheet(doc));
    assert.ok(doc.activeElement === entry);
    assert.equal(entry.getAttribute("aria-expanded"), "false");
    // A button next to a failure opens its own topic.
    app.ctx.help("connect");
    assert.equal(sheet(doc).querySelector("h2").textContent, "Connect two computers");
  } finally { stop(); }
});

test("help can be retried when the guide does not load", async () => {
  const { doc, fake, ipc, stop } = await startApp();
  try {
    let fail = true;
    const answer = fake.handlers.help_text;
    ipc.useFake({ ...fake, handlers: { ...fake.handlers, help_text: () => { if (fail) throw new Error("no"); return answer(); } } });
    doc.querySelector("[data-help]").click();
    await settle(); await settle();
    const retry = sheet(doc).querySelector('[data-action="help-retry"]');
    assert.ok(retry);
    fail = false;
    retry.click();
    await settle(); await settle();
    assert.ok(sheet(doc).querySelector("[data-help-topic]"));
  } finally { stop(); }
});

test("dismissed messages stay in the list until the app closes", async () => {
  const { doc, app, stop } = await startApp();
  try {
    const entry = doc.querySelector("[data-messages]");
    assert.equal(entry.hidden, true);
    app.ctx.notify("Only a hint", { ifIdle: true, panel: "devices" });
    assert.equal(entry.hidden, true, "hints repeat what a panel shows");
    app.ctx.dismiss_notice(app.ctx.notify("First message"));
    app.ctx.dismiss_notice(app.ctx.notify("Report.pdf from Laptop", { panel: "transfer", label: "View transfer", offer: "gone" }));
    assert.equal(entry.hidden, false);
    entry.click();
    const texts = () => sheet(doc).querySelectorAll("p").map(p => p.textContent).slice(0, -1);
    assert.deepEqual(texts(), ["Report.pdf from Laptop", "First message"]);
    // A new message arrives on top and does not take the focus.
    const open = sheet(doc).querySelector('[data-action="message-open"]');
    open.focus();
    app.ctx.notify("Third message");
    assert.equal(texts()[0], "Third message");
    assert.ok(doc.activeElement === open);
    // The same message again moves up instead of filling the list.
    app.ctx.notify("First message");
    assert.deepEqual(texts(), ["First message", "Third message", "Report.pdf from Laptop"]);
    open.click();
    assert.ok(!sheet(doc));
    assert.equal(doc.querySelector('[data-panel="transfer"]').hidden, false);
    for (let i = 0; i < 40; i++) app.ctx.notify(`Message ${i}`);
    entry.click();
    assert.equal(sheet(doc).querySelectorAll("li").length, 30);
    entry.click();
    assert.ok(!sheet(doc), "the button closes the list again");
  } finally { stop(); }
});
