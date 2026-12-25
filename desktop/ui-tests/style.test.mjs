// The visual scale lives in ui/style/base.css. Panels use its names, so one change reaches every screen.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";

const dir = new URL("../ui/style/", import.meta.url);
const css = Object.fromEntries(readdirSync(dir).filter(name => name.endsWith(".css")).map(name =>
  [name, readFileSync(new URL(name, dir), "utf8").replace(/\/\*[^]*?\*\//g, "").replace(/url\("data:[^"]*"\)/g, "url()")]));
const all = Object.values(css).join("\n");

function* declarations(properties) {
  const pattern = new RegExp(`(?<![\\w-])(${properties})\\s*:\\s*([^;{}]+)`, "g");
  for (const [file, text] of Object.entries(css)) {
    for (const [, property, value] of text.matchAll(pattern)) yield { file, property, value: value.trim() };
  }
}
const list = found => found.map(({ file, property, value }) => `${file}: ${property}: ${value}`).join("\n");

test("text sizes come from the named scale", () => {
  const sizes = /^(?:var\(--(?:font-[a-z]+|caption)\)|inherit|0)$/;
  const wrong = [...declarations("font-size")].filter(({ value }) => !sizes.test(value));
  // The shorthand names a size too: "650 var(--font-section)/1.3 var(--display)".
  wrong.push(...[...declarations("font")].filter(({ value }) => value !== "inherit" && !/var\(--(?:font-[a-z]+|caption)\)/.test(value)));
  assert.equal(list(wrong), "");
  const names = new Set(all.match(/--(?:font-[a-z]+|caption)(?=\s*:)/g));
  // Five for text, one for the pairing code and one for the monitor numbers.
  assert.ok(names.size <= 7, `${names.size} text sizes: ${[...names].join(", ")}`);
});

test("corner radii come from the named scale", () => {
  // The drawn monitors on Home scale with the window, so their corners do too.
  const wrong = [...declarations("border-radius")].filter(({ value }) => !/^(?:clamp|max)\([^)]*vw/.test(value) &&
    value.replace(/calc\([^]*?\)\s*$/, m => m.includes("var(--") ? "0" : m).split(/\s+/)
      .some(part => !/^(?:var\(--(?:radius-[a-z]+|control-radius|panel-radius|round)\)|inherit|0|50%)$/.test(part)));
  assert.equal(list(wrong), "");
});

test("colours are named once, in base.css", () => {
  const colour = /#[0-9a-f]{3,8}\b|\b(?:rgba?|hsla?|oklch|lab)\(|(?<![\w-])(?:white|black|red|green|blue|gray|grey|orange|yellow)(?![\w-])/i;
  const wrong = [];
  for (const [file, text] of Object.entries(css)) {
    for (const [, property, value] of text.matchAll(/([\w-]+)\s*:\s*([^;{}]+)/g)) {
      if (property.endsWith("mask-image")) continue; // Black in a mask is a shape, not a colour.
      if (colour.test(value) && !(file === "base.css" && property.startsWith("--"))) wrong.push({ file, property, value });
    }
  }
  assert.equal(list(wrong), "");
});

test("spacing uses the shared steps", () => {
  const steps = new Set([0, 1, 2, 4, 6, 8, 12, 16, 20, 24, 28, 32, 40]);
  const wrong = [...declarations("(?:padding|margin|gap|row-gap|column-gap)(?:-(?:top|right|bottom|left|inline|block)(?:-(?:start|end))?)?")]
    .filter(({ value }) => !/^(?:calc|clamp|min|max)\(/.test(value) && (value.match(/-?[\d.]+px/g) ?? []).some(px => !steps.has(Math.abs(parseFloat(px)))));
  assert.equal(list(wrong), "");
});

test("windows change at a few shared sizes", () => {
  const widths = new Set(), heights = new Set();
  for (const [, side, axis, size] of all.matchAll(/\((min|max)-(width|height):\s*(\d+)px\)/g)) {
    (axis === "width" ? widths : heights).add(side === "min" ? size - 1 : +size);
  }
  assert.equal([...widths].sort((a, b) => a - b).join(), "460,640,780,960");
  assert.equal([...heights].sort((a, b) => a - b).join(), "460,660,760");
});

test("every name in use exists, and no name is left over", () => {
  const defined = new Set(all.match(/(?<![\w-])--[\w-]+(?=\s*:)/g));
  const scripts = readdirSync(new URL("../ui/", import.meta.url), { recursive: true }).filter(name => name.endsWith(".js"))
    .map(name => readFileSync(new URL(`../ui/${name.replaceAll("\\", "/")}`, import.meta.url), "utf8")).join("\n");
  const used = new Set([...all.matchAll(/var\((--[\w-]+)/g)].map(m => m[1]));
  const fromScripts = new Set(scripts.match(/--[a-z][\w-]*/g));
  assert.equal([...used].filter(name => !defined.has(name) && !fromScripts.has(name)).join(), "");
  assert.equal([...defined].filter(name => !used.has(name) && !fromScripts.has(name)).join(), "");
});

test("primary actions and switches have one look", () => {
  assert.equal(all.match(/var\(--primary-depth\)/g).length, 1);
  assert.equal(all.match(/var\(--switch-track\)/g).length, 2, "the switch, and the outline of a choice in the pairing dialog");
});

// WCAG contrast, with translucent surfaces laid over the window's own colour.
function tokens(text) { return Object.fromEntries([...text.matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)].map(m => [m[1], m[2].trim()])); }
function parse(value) {
  const hex = /^#([0-9a-f]{3,8})$/i.exec(value)?.[1];
  if (hex) {
    const full = hex.length < 6 ? [...hex].map(c => c + c).join("") : hex;
    return [0, 2, 4, 6].map(i => i < full.length ? parseInt(full.slice(i, i + 2), 16) / (i === 6 ? 255 : 1) : 1);
  }
  const parts = /^rgba?\(([^)]+)\)$/.exec(value)?.[1].split(/[,\s/]+/).filter(Boolean).map(Number);
  assert.ok(parts, `cannot read the colour ${value}`);
  return [...parts, 1].slice(0, 4);
}
const over = ([r, g, b, a], under) => [r, g, b].map((c, i) => c * a + under[i] * (1 - a)).concat(1);
const luminance = rgb => rgb.slice(0, 3).map(c => c / 255).map(c => c <= .04045 ? c / 12.92 : ((c + .055) / 1.055) ** 2.4)
  .reduce((sum, c, i) => sum + c * [.2126, .7152, .0722][i], 0);
const contrast = (a, b) => { const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x); return (hi + .05) / (lo + .05); };

const root = css["base.css"];
const dark = /prefers-color-scheme:\s*dark\)\s*\{\s*:root[^{]*\{([^}]*)\}/.exec(root)[1];
const light = tokens(/:root\s*\{([^}]*)\}/.exec(root)[1]);
for (const [theme, names] of [["light", light], ["dark", { ...light, ...tokens(dark) }]]) {
  test(`text is readable on every surface in the ${theme} theme`, () => {
    const base = parse(names["--backdrop"]);
    const card = over(parse(names["--card"]), base);
    const surfaces = {
      backdrop: base, card, sidebar: over(parse(names["--glass"]), base), notice: over(parse(names["--surface"]), base),
      "button on a card": over(parse(names["--soft"]), card), "tinted area on a card": over(parse(names["--accent-soft"]), card),
    };
    const poor = [];
    for (const ink of ["ink", "muted", "accent", "link", "danger", "success", "warning"]) {
      for (const [name, surface] of Object.entries(surfaces)) {
        // A tint is only behind normal text and its own accent.
        if (name.startsWith("tinted") && !["ink", "muted", "accent"].includes(ink)) continue;
        const ratio = contrast(over(parse(names[`--${ink}`]), surface), surface);
        if (ratio < 4.5) poor.push(`${ink} on ${name}: ${ratio.toFixed(2)}`);
      }
    }
    const label = contrast(parse(names["--on-accent"]), parse(names["--fill"]));
    if (label < 4.5) poor.push(`label on a primary button: ${label.toFixed(2)}`);
    assert.equal(poor.join("\n"), "");
  });
}
