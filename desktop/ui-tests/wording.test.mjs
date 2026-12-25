// The glossary in CONTRIBUTING.md, checked against every string people can read.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { UI_DIR } from "./harness.mjs";

function files(dir) {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap(entry => {
    const file = path.join(dir, entry.name);
    if (entry.isDirectory()) return files(file);
    // The self test drives the panels. It never shows its own text.
    return /\.(js|html)$/.test(entry.name) && entry.name !== "selftest.js" ? [file] : [];
  });
}

// Prose has a space or starts with a capital. Selectors, keys and class names
// are not shown to anybody. Expressions inside a template are code.
export function visibleText(source, html = false) {
  const found = [];
  source.replaceAll("\r", "").split("\n").forEach((raw, i) => {
    const line = raw.replace(/^\s*(\/\/|\*|\/\*).*$|(?<![:"'])\/\/ .*$/g, "");
    const literals = html ? /"([^"]*)"|>([^<>]+)</g : /"((?:[^"\\]|\\.)*)"|`((?:[^`\\]|\\.)*)`/g;
    for (const match of line.matchAll(literals)) {
      let text = match[1] ?? match[2];
      for (let before; before !== text;) {
        before = text;
        text = text.replace(/\$\{[^{}]*\}/g, "…");
      }
      if (/^width=device-width/.test(text) || !/^[A-Z“]|[ ’]/.test(text) || /^[[.#]|data-|=>|querySelector|^[a-z0-9_: -]+$/.test(text)) continue;
      found.push([i + 1, text]);
    }
  });
  return found;
}

// "Devices" is only the name of one page.
const PAGE_NAME = /^Devices$|\b(?:Open|Check|in|open) Devices\b|→ Devices\b/g;
const BANNED = [
  [/\bdevices?\b/i, "computer"],
  [/\bnearby devices?\b|\badd (?:a )?device\b/i, "Connect a computer"],
  [/\ballow pairing\b|\bpair a (?:device|computer)\b/i, "Connect a computer"],
  [/\bshare one pointer\b/i, "shared pointer"],
  [/\b(?:review|manage|customize) permissions\b|\bpermissions and settings\b/i, "access, or system permissions"],
  [/\bdevice integrations\b/i, "Experimental features"],
];

test("the interface uses the glossary's words", () => {
  const problems = [];
  for (const file of files(UI_DIR)) {
    const name = path.relative(UI_DIR, file).replaceAll("\\", "/");
    for (const [line, text] of visibleText(fs.readFileSync(file, "utf8"), file.endsWith(".html"))) {
      const rest = text.replace(PAGE_NAME, "");
      for (const [word, use] of BANNED) {
        if (word.test(rest)) problems.push(`${name}:${line} “${text}” · use ${use}`);
      }
      // Between computers it is access. Permissions come from the system.
      if (/\bpermissions?\b/i.test(rest) && !/\bsystem\b|desktop permission prompt/i.test(rest) && !name.startsWith("panels/onboarding"))
        problems.push(`${name}:${line} “${text}” · use access, or system permissions`);
    }
  }
  assert.deepEqual(problems, []);
});

// Rust joins a string over several lines. Its messages reach the same screens.
test("connection advice from the engine uses the same words", () => {
  const source = fs.readFileSync(path.join(UI_DIR, "../../src/netdiag.rs"), "utf8").replaceAll("\r", "");
  const start = source.indexOf("fn advice_for");
  const advice = [...source.slice(start, source.indexOf("\n}\n", start)).matchAll(/"((?:[^"\\]|\\[^])*)"/g)]
    .map(([, text]) => text.replace(/\\\n\s*/g, ""));
  assert.ok(advice.length > 10, "the advice was not found");
  assert.deepEqual(advice.filter(text => /\bdevices?\b/i.test(text)), []);
});

test("the wording check reads prose and leaves code alone", () => {
  const read = source => visibleText(source).map(([, text]) => text);
  assert.deepEqual(read('el("p", {}, "Add device");'), ["Add device"]);
  assert.deepEqual(read("`Allow ${names.map(n => n.device)} here`"), ["Allow … here"]);
  assert.deepEqual(read('q("[data-device]"); // The device goes here'), []);
});
