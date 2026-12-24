// Harness bersama tes UI: DOM tiruan minimal, pembaca fixtures/ipc, useFake, pemuat panel.
// Tanpa dependensi npm.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
export const UI_DIR = path.resolve(here, "../ui");
export const FIXTURES_DIR = path.resolve(here, "../../fixtures/ipc");
export const PANELS = ["home", "devices", "onboarding", "layout", "transfer", "broadcast", "connect", "settings"];

export class Element {
  constructor(tag = "div", doc = null) {
    this.tagName = tag.toUpperCase();
    // Tautan balik tidak enumerable: asersi gagal atas elemen tidak menelusuri seluruh pohon/dokumen
    // (diff Myers Node membengkak ~8·N² byte; pernah memicu kode 97).
    const hide = { writable: true, configurable: true, enumerable: false };
    Object.defineProperties(this, {
      ownerDocument: { ...hide, value: doc },
      parent: { ...hide, value: null },
      listeners: { ...hide, value: new Map() },
      _text: { ...hide, value: "" },
    });
    this.attrs = new Map();
    this.children = [];
    this.style = {};
    this.dataset = {};
    this.classList = {
      add: (...c) => this._cls(c, true),
      remove: (...c) => this._cls(c, false),
      contains: (c) => (this.attrs.get("class") ?? "").split(/\s+/).includes(c),
    };
  }
  // Seperti DOM: menyetel textContent membuang semua anak. Getter hanya teks elemen ini
  // (penyederhanaan: tidak menggabungkan teks anak).
  get firstChild() {
    if (!this._text) return this.children[0] ?? null;
    const parent = this;
    return {
      nodeType: 3,
      get textContent() { return parent._text; },
      set textContent(text) { parent._text = String(text ?? ""); },
    };
  }
  get textContent() { return this._text; }
  set textContent(v) { this._text = String(v ?? ""); this.children.length = 0; }
  _cls(list, on) {
    const set = new Set((this.attrs.get("class") ?? "").split(/\s+/).filter(Boolean));
    for (const c of list) (on ? set.add(c) : set.delete(c));
    this.attrs.set("class", [...set].join(" "));
  }
  setAttribute(k, v) { this.attrs.set(k, String(v)); }
  getAttribute(k) { return this.attrs.has(k) ? this.attrs.get(k) : null; }
  removeAttribute(k) { this.attrs.delete(k); }
  hasAttribute(k) { return this.attrs.has(k); }
  get hidden() { return this.attrs.has("hidden"); }
  set hidden(v) { if (v) this.attrs.set("hidden", ""); else this.attrs.delete("hidden"); }
  contains(n) { for (; n; n = n.parent) if (n === this) return true; return false; }
  closest(sel) { for (let n = this; n; n = n.parent) if (n._matches?.(sel)) return n; return null; }
  remove() {
    if (this.parent) this.parent.children = this.parent.children.filter(c => c !== this);
    this.parent = null;
  }
  insertBefore(c, ref) {
    if (!ref) return this.appendChild(c);
    const at = this.children.indexOf(ref);
    if (at === -1) throw new Error("Unknown reference node");
    c.parent = this;
    this.children.splice(at, 0, c);
    return c;
  }
  appendChild(c) { c.parent = this; this.children.push(c); return c; }
  append(...cs) { for (const c of cs) this.appendChild(c); }
  replaceChildren(...cs) {
    // Detached rows must no longer pass the current list's contains() check.
    for (const child of this.children) if (child.parent === this) child.parent = null;
    this.children = [];
    this.append(...cs);
  }
  addEventListener(t, fn) { const s = this.listeners.get(t) ?? new Set(); s.add(fn); this.listeners.set(t, s); }
  removeEventListener(t, fn) { this.listeners.get(t)?.delete(fn); }
  dispatch(t, ev = {}) { for (const fn of [...(this.listeners.get(t) ?? [])]) fn({ type: t, target: this, ...ev }); }
  // Seperti peramban: tombol beratribut disabled tidak menerima klik.
  click() { if (this.attrs.has("disabled") || this.disabled === true) return; this.dispatch("click"); }
  _matches(sel) {
    const m = /^([a-z][a-z0-9]*)?(?:\[([\w-]+)(?:="([^"]*)")?\])?$/i.exec(sel.trim());
    if (!m) return false;
    const [, tag, attr, val] = m;
    if (tag && this.tagName !== tag.toUpperCase()) return false;
    if (attr && !this.attrs.has(attr)) return false;
    if (attr && val !== undefined && this.attrs.get(attr) !== val) return false;
    return true;
  }
  querySelectorAll(sel) {
    const out = [];
    const walk = (n) => { for (const c of n.children) { if (c._matches(sel)) out.push(c); walk(c); } };
    walk(this);
    return out;
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] ?? null; }
}

/** Dokumen tiruan dengan nav + satu section per panel (cermin index.html). */
export function createDocument(panels = PANELS) {
  const doc = new Element("html");
  doc.ownerDocument = doc;
  const body = doc.appendChild(new Element("body", doc));
  const sidebar = body.appendChild(new Element("aside", doc));
  sidebar.setAttribute("data-sidebar", "");
  const toolbar = body.appendChild(new Element("header", doc));
  toolbar.setAttribute("data-toolbar", "");
  const labels = { home: "Workspace", transfer: "Sharing", broadcast: "Broadcast", settings: "Settings" };
  for (const p of panels.filter(p => Object.hasOwn(labels, p))) {
    const b = new Element("button", doc);
    b.setAttribute("data-nav", p);
    b.textContent = labels[p];
    sidebar.append(b);
  }
  for (const p of panels) {
    const s = new Element("section", doc);
    s.setAttribute("data-panel", p);
    body.append(s);
  }
  const n = new Element("div", doc);
  n.setAttribute("data-notice", "");
  body.append(n);
  doc.createElement = (t) => new Element(t, doc);
  doc.createTextNode = text => {
    const node = new Element("#text", doc);
    node.nodeType = 3;
    node.textContent = text;
    return node;
  };
  return doc;
}

/** Baca semua fixtures/ipc/*.json menjadi bentuk D-a: { state, events }. */
export function readRawFixtures(dir = FIXTURES_DIR) {
  const events = {};
  let state;
  for (const f of fs.readdirSync(dir).filter((x) => x.endsWith(".json")).sort()) {
    const data = JSON.parse(fs.readFileSync(path.join(dir, f), "utf8"));
    const name = f.slice(0, -5);
    if (name === "app_state") state = data;
    else events[name] = data;
  }
  return { state, events };
}

export async function lib(name) {
  return import(pathToFileURL(path.join(UI_DIR, "lib", `${name}.js`)).href);
}

/** Pasang fixture ke ipc palsu; kembalikan { raw, fake, ipc, state }. */
export async function setupFake(raw = readRawFixtures()) {
  const ipc = await lib("ipc");
  const fixtures = await lib("fixtures");
  const state = await lib("state");
  const fake = fixtures.toFake(raw);
  ipc.useFake(fake);
  state.reset();
  return { raw, fake, ipc, state };
}

/** Muat panel dan pasang ke section baru dengan ctx. opsi: { raw, ctx } */
export async function mountPanel(name, opts = {}) {
  const env = await setupFake(opts.raw);
  const doc = createDocument([name]);
  const root = doc.querySelector(`[data-panel="${name}"]`);
  const drops = [];
  const notes = [];
  const ctx = {
    ipc: env.ipc,
    state: env.state,
    on_file_drop(fn) { drops.push(fn); return () => drops.splice(drops.indexOf(fn), 1); },
    notify(t) { notes.push(t); },
    ...(opts.ctx ?? {}),
  };
  const mod = await import(pathToFileURL(path.join(UI_DIR, "panels", `${name}.js`)).href);
  const panel = mod.mount(root, ctx);
  return { ...env, root, ctx, panel, drops, notes, doc };
}
