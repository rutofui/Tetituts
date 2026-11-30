// Panel "settings" (WS-53): pengaturan perangkat (K-5 settings_get/settings_set/pick_receive_dir, K-7).
// Tidak pernah menyentuh global Tauri; semua lewat ctx.
import { supportFor, localOs, STATUS_NOT_IN_BUILD } from "./connect.js";

const MAX_NAME_BYTES = 63; // proto::MAX_NAME_BYTES
const MODS = ["ctrl", "alt", "shift", "meta"];
const MOD_LABEL = { ctrl: "Ctrl", alt: "Alt/Option", shift: "Shift", meta: "Meta/Cmd/Win" };
const EXPERIMENTAL = [
  ["drag_native", "Seret berkas native"],
  ["ble", "Bluetooth (BLE)"],
  ["wayland", "Wayland"],
];

// ---- Port JS dari ports::key_name_usage (kosakata W3C KeyboardEvent.code) ----
const NAMED_KEYS = new Set([
  "Enter", "Escape", "Backspace", "Tab", "Space", "Minus", "Equal", "BracketLeft", "BracketRight",
  "Backslash", "Semicolon", "Quote", "Backquote", "Comma", "Period", "Slash", "CapsLock",
  "PrintScreen", "ScrollLock", "Pause", "Insert", "Home", "PageUp", "Delete", "End", "PageDown",
  "ArrowRight", "ArrowLeft", "ArrowDown", "ArrowUp",
]);

function keyKnown(name) {
  if (typeof name !== "string") return false;
  if (/^Key[A-Z]$/.test(name)) return true;
  // Bentuk kanonis saja: tanpa nol di depan (F01, Digit+1 ditolak).
  const n = /^Digit(0|[1-9])$/.exec(name);
  if (n) return true;
  const f = /^F([1-9]\d?)$/.exec(name);
  if (f) return Number(f[1]) <= 24;
  return NAMED_KEYS.has(name);
}

/** Port `Chord::is_valid`: key dikenal dan minimal satu modifier aktif. */
export function chordValid(chord) {
  return !!chord && keyKnown(chord.key) && MODS.some((m) => chord[m] === true);
}

const utf8Len = (s) => new TextEncoder().encode(s).length;

/** Validasi Settings (port boleh berupa string dari kontrol). -> { ok, errors: { <bidang>: pesan } } */
export function validateSettings(s) {
  const errors = {};
  const name = typeof s?.name === "string" ? s.name.trim() : "";
  if (!name) errors.name = "Nama perangkat tidak boleh kosong.";
  else if (utf8Len(name) > MAX_NAME_BYTES) errors.name = `Nama terlalu panjang (maksimal ${MAX_NAME_BYTES} byte).`;
  const raw = typeof s?.port === "string" ? s.port.trim() : s?.port;
  const port = typeof raw === "string" ? (/^\d+$/.test(raw) ? Number(raw) : NaN) : raw;
  if (!Number.isInteger(port) || port < 1 || port > 65535) errors.port = "Port harus bilangan bulat 1 sampai 65535.";
  if (!chordValid(s?.chord)) errors.chord = "Chord harus punya minimal satu modifier dan tuts yang dikenal (mis. Escape, KeyQ, F12).";
  return { ok: Object.keys(errors).length === 0, errors };
}

const errText = (e) => e?.message ?? String(e);

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const el = (tag, attrs = {}, text) => {
    const n = doc.createElement(tag);
    for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, v);
    if (text !== undefined) n.textContent = text;
    return n;
  };
  const cleanups = [];
  const on = (node, ev, fn) => { node.addEventListener(ev, fn); cleanups.push(() => node.removeEventListener(ev, fn)); };

  let alive = true;
  let latest = null; // Settings terbaru dari backend (settings_get / state.settings); dasar collect()
  const touched = new Set(); // nama kontrol yang disunting pengguna; tidak ditimpa refill
  let saving = false;
  let support = ctx.state?.get?.()?.support;

  // ---- DOM ----
  const form = el("div", { class: "settings-form" });
  const errs = {};
  const controls = {};
  const supports = {};
  const row = (key, label, control, withSupport, forId) => {
    const r = el("div", { class: "settings-row" });
    const l = el("label", forId ? { for: forId } : {}, label);
    r.append(l, control);
    if (withSupport) { supports[key] = el("span", { class: "settings-support", "data-support": key }); r.append(supports[key]); }
    errs[key] = el("span", { class: "settings-error", "data-error": key, role: "alert" });
    r.append(errs[key]);
    form.append(r);
  };
  const input = (field, type, id = `settings-${field}`) => (controls[field] = el("input", { type, "data-field": field, id }));
  const checkbox = (field, id) => input(field, "checkbox", id);
  const line = (key, label, field, type, withSupport) => row(key, label, input(field, type), withSupport, `settings-${field}`);

  line("name", "Nama perangkat", "name", "text");
  line("port", "Port", "port", "number");
  line("listening", "Terima koneksi", "listening", "checkbox");
  line("controller", "Gunakan komputer ini sebagai pengendali", "controller", "checkbox", true);
  const dirVal = el("span", { class: "settings-dir", "data-field": "receive_dir", id: "settings-receive_dir" });
  const pick = el("button", { type: "button", "data-action": "pick-dir", "aria-label": "Pilih folder penerimaan" }, "Pilih folder");
  const dirBox = el("span", {});
  dirBox.append(dirVal, pick);
  row("receive_dir", "Folder penerimaan", dirBox, false, "settings-receive_dir");
  const chordBox = el("span", { class: "settings-chord" });
  for (const m of MODS) {
    const lab = el("label", {}, MOD_LABEL[m]);
    const cb = (controls[`chord_${m}`] = el("input", { type: "checkbox", "data-field": `chord_${m}`, id: `settings-chord_${m}` }));
    lab.append(cb);
    chordBox.append(lab);
  }
  chordBox.append((controls.chord_key = el("input", { type: "text", "data-field": "chord_key", id: "settings-chord_key", "aria-label": "Tuts chord", placeholder: "Escape" })));
  row("chord", "Chord kembali ke lokal", chordBox, false, "settings-chord_key");
  line("auto_accept_files", "Terima file otomatis", "auto_accept_files", "checkbox", true);
  line("autostart", "Mulai saat masuk", "autostart", "checkbox");
  form.append(el("h3", {}, "Fitur eksperimental"));
  form.append(el("p", { class: "settings-hint", "data-role": "experimental_restart" }, "Perlu mulai ulang aplikasi agar perubahan fitur eksperimental berlaku."));
  for (const [k, label] of EXPERIMENTAL) row(k, label, checkbox(`exp_${k}`, `settings-experimental-${k}`), true, `settings-experimental-${k}`);
  const formErr = el("div", { class: "settings-error", "data-error": "form", role: "alert" });
  const save = el("button", { type: "button", "data-action": "save" }, "Simpan");
  form.append(formErr, save);
  root.replaceChildren(form);

  // ---- model <-> kontrol ----
  let draftDir = ""; // path + label terpilih
  let draftDirLabel = "";
  const mine = (f) => !touched.has(f);
  /** Isi ulang kontrol yang belum disunting dari `latest`. */
  function fill() {
    const s = latest;
    if (!s) return;
    if (mine("name")) controls.name.value = s.name ?? "";
    if (mine("port")) controls.port.value = String(s.port ?? "");
    if (mine("listening")) controls.listening.checked = !!s.listening;
    if (mine("controller")) controls.controller.checked = !!s.controller;
    if (mine("receive_dir")) { draftDir = s.receive_dir ?? ""; draftDirLabel = ""; showDir(); }
    for (const m of MODS) if (mine(`chord_${m}`)) controls[`chord_${m}`].checked = !!s.chord?.[m];
    if (mine("chord_key")) controls.chord_key.value = s.chord?.key ?? "";
    if (mine("auto_accept_files")) controls.auto_accept_files.checked = !!s.auto_accept_files;
    if (mine("autostart")) controls.autostart.checked = !!s.autostart;
    for (const [k] of EXPERIMENTAL) if (mine(`exp_${k}`)) controls[`exp_${k}`].checked = !!s.experimental?.[k];
  }
  function showDir() { dirVal.textContent = draftDirLabel ? `${draftDirLabel} (${draftDir})` : draftDir; }

  /** Objek Settings LENGKAP: dasar `latest`, hanya bidang `touched` ditimpa dari kontrol. */
  function collect() {
    const out = { ...latest, experimental: { ...(latest?.experimental ?? {}) } };
    const chord = { ...(latest?.chord ?? {}) };
    if (touched.has("name")) out.name = controls.name.value.trim();
    if (touched.has("port")) out.port = controls.port.value;
    for (const f of ["listening", "controller", "auto_accept_files", "autostart"]) if (touched.has(f)) out[f] = !!controls[f].checked;
    if (touched.has("receive_dir")) out.receive_dir = draftDir;
    for (const m of MODS) if (touched.has(`chord_${m}`)) chord[m] = !!controls[`chord_${m}`].checked;
    if (touched.has("chord_key")) chord.key = controls.chord_key.value.trim();
    out.chord = chord;
    for (const [k] of EXPERIMENTAL) if (touched.has(`exp_${k}`)) out.experimental[k] = !!controls[`exp_${k}`].checked;
    return out;
  }

  function showSupport() {
    const os = ctx.os ?? localOs();
    const labels = {
      controller: supportFor(support, { os, role: "controller", feature: "capture" }),
      auto_accept_files: supportFor(support, { os, feature: "file_transfer" }),
      drag_native: supportFor(support, { os, feature: "drag_native" }),
      ble: supportFor(support, { os, route: "ble" }),
      wayland: supportFor(support, { os: "linux_wayland" }),
    };
    for (const [k, node] of Object.entries(supports)) {
      node.textContent = labels[k] ?? "";
      node.hidden = !labels[k];
    }
    // C-4: sakelar tanpa efek di build ini dinonaktifkan. drag_native belum punya kode sama
    // sekali; ble hanya ada bila desktop dikompilasi dengan fitur `ble`.
    const inert = {
      drag_native: true,
      ble: (support ?? []).some((c) => c.route === "ble" && c.status === STATUS_NOT_IN_BUILD),
    };
    for (const [k, off] of Object.entries(inert)) {
      const c = controls[`exp_${k}`];
      if (off) { c.setAttribute("disabled", ""); c.setAttribute("aria-disabled", "true"); }
      else { c.removeAttribute("disabled"); c.removeAttribute("aria-disabled"); }
    }
  }

  const clearErrors = () => { for (const n of Object.values(errs)) n.textContent = ""; formErr.textContent = ""; };

  // ---- aksi ----
  async function doSave() {
    if (saving) return;
    clearErrors();
    if (!latest) { formErr.textContent = "Pengaturan belum dimuat; tidak bisa menyimpan."; return; }
    const base = latest; // R-1: update(state) selama invoke lebih baru dari s
    const sent = new Set(touched); // R-2: suntingan selama invoke tetap ditandai
    const s = collect();
    const v = validateSettings(s);
    if (!v.ok) {
      for (const [k, msg] of Object.entries(v.errors)) errs[k].textContent = msg;
      return;
    }
    s.port = Number(String(s.port).trim());
    saving = true;
    save.setAttribute("disabled", "");
    try {
      await ctx.ipc.invoke("settings_set", { settings: s });
      if (!alive) return;
      if (latest === base) latest = s;
      for (const f of sent) touched.delete(f);
      fill();
      ctx.notify("Pengaturan disimpan");
    } catch (e) {
      if (alive) formErr.textContent = `Gagal menyimpan: ${errText(e)}`;
    } finally {
      saving = false;
      save.removeAttribute("disabled");
    }
  }

  async function doPick() {
    clearErrors();
    let r;
    try { r = await ctx.ipc.invoke("pick_receive_dir"); } catch (e) { if (alive) formErr.textContent = `Gagal memilih folder: ${errText(e)}`; return; }
    if (!alive || !r || typeof r.path !== "string" || !r.path) return; // batal = tidak berubah
    draftDir = r.path;
    draftDirLabel = r.label ?? "";
    showDir();
    touched.add("receive_dir");
  }

  for (const [f, c] of Object.entries(controls)) {
    const mark = () => { touched.add(f); };
    on(c, "input", mark);
    on(c, "change", mark);
  }
  on(save, "click", () => { void doSave(); });
  on(pick, "click", () => { void doPick(); });

  // ---- muat awal: settings_get, cadangan state.settings ----
  showSupport();
  (async () => {
    let s;
    try { s = await ctx.ipc.invoke("settings_get"); } catch (e) {
      s = ctx.state?.get?.()?.settings;
      if (!s && alive) formErr.textContent = `Gagal memuat pengaturan: ${errText(e)}`;
    }
    if (alive && s) { latest = s; fill(); }
  })();

  return {
    update(state) {
      support = state?.support;
      showSupport();
      // Pengaturan berubah dari luar panel: ikuti, kecuali kontrol yang sedang disunting.
      if (state?.settings) { latest = state.settings; fill(); }
    },
    unmount() {
      alive = false;
      for (const fn of cleanups.splice(0)) fn();
      root.replaceChildren();
    },
  };
}
