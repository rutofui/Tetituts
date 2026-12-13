import { KEY_LABELS, modifierLabels } from "../lib/keyboard.js";
import { EVENTS } from "../lib/ipc.js";
import { element } from "../lib/dom.js";
import { supportFor, localOs, availableBackends, renderSupportLabel, LABEL_NOT_IN_BUILD, LABEL_NOT_DONE } from "../lib/support.js";

const MAX_NAME_BYTES = 63; // proto::MAX_NAME_BYTES
const MODS = ["ctrl", "alt", "shift", "meta"];
const EXPERIMENTAL = [
  ["drag_native", "Drag files between devices"],
  ["ble", "Bluetooth"],
  ["wayland", "Wayland"],
];

/** Port `Chord::is_valid` + aturan desktop (cmd_settings::validate_for): key dikenal dan minimal
 *  satu dari Ctrl, Alt/Option, atau Meta aktif. Shift saja ditolak karena akan memakan ketikan
 *  huruf besar dan simbol di perangkat yang sedang dikendalikan. */
export function chordValid(chord) {
  return !!chord && KEY_LABELS.has(chord.key) && ["ctrl", "alt", "meta"].some((m) => chord[m] === true);
}

const utf8Len = (s) => new TextEncoder().encode(s).length;

/** Validasi Settings (port boleh berupa string dari kontrol). -> { ok, errors: { <bidang>: pesan } } */
export function validateSettings(s) {
  const errors = {};
  const rawName = typeof s?.name === "string" ? s.name : "";
  const name = rawName.trim();
  if (!name) errors.name = "Enter a device name.";
  else if (/[\x00-\x1f\x7f]/.test(rawName)) errors.name = "Remove control characters from the device name.";
  else if (utf8Len(name) > MAX_NAME_BYTES) errors.name = `Keep the device name to ${MAX_NAME_BYTES} bytes or less.`;
  const raw = typeof s?.port === "string" ? s.port.trim() : s?.port;
  const port = typeof raw === "string" ? (/^\d+$/.test(raw) ? Number(raw) : NaN) : raw;
  if (!Number.isInteger(port) || port < 1 || port > 65535) errors.port = "Enter a whole number from 1 to 65535 for the port.";
  if (!chordValid(s?.chord)) {
    errors.chord = KEY_LABELS.has(s?.chord?.key) && s?.chord?.shift
      ? "Add Ctrl, Alt/Option, or Cmd/Win. Using Shift alone interferes with typing capital letters."
      : "Choose Ctrl, Alt/Option, or Cmd/Win, plus one main key.";
  }
  return { ok: Object.keys(errors).length === 0, errors };
}

const errText = (e) => e?.message ?? String(e);
const AUTO_UPDATE_KEY = "tetituts.autoUpdate";

// Keep the canonical path for IPC. Only ordinary Windows drives and UNC shares
// have a shorter equivalent. Other device namespaces must stay intact.
function displayFolder(path, os) {
  if (os !== "windows") return path;
  return path.replace(/^\\\\\?\\(?=[a-z]:\\)/i, "").replace(/^\\\\\?\\UNC\\/i, "\\\\");
}

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  const el = element.bind(null, doc);
  const cleanups = [];
  const on = (node, ev, fn) => { node.addEventListener(ev, fn); cleanups.push(() => node.removeEventListener(ev, fn)); };

  let alive = true;
  let latest = null; // Settings terbaru dari backend (settings_get / state.settings); dasar collect()
  const touched = new Set(); // nama kontrol yang disunting pengguna; tidak ditimpa refill
  let saving = false;
  let actual = ctx.state?.get?.()?.me;
  let bindError = "";
  let retrying = false;
  let picking = false;
  let installing = false;
  let support = ctx.state?.get?.()?.support;

  // ---- DOM ----
  const form = el("div", { class: "settings-form" });
  const group = (icon, title, parent = form) => {
    const id = `settings-group-${icon}`;
    const section = el("section", { class: "panel-group", "aria-labelledby": id });
    section.append(el("h3", { id, class: "group-title", "data-icon": icon }, title));
    parent.append(section);
    return section;
  };
  const errs = {};
  const controls = {};
  const supports = {};
  const row = (section, key, label, control, withSupport, forId) => {
    const r = el("div", { class: "settings-row" });
    const l = forId ? el("label", { for: forId }, label) : el("span", { class: "settings-label" }, label);
    r.append(l, control);
    if (withSupport) {
      const id = `settings-support-${key}`;
      supports[key] = el("span", { id, class: "settings-support", "data-support": key });
      control.setAttribute("aria-describedby", id);
      r.append(supports[key]);
    }
    errs[key] = el("span", { id: `settings-error-${key}`, class: "settings-error", "data-error": key, role: "alert" });
    r.append(errs[key]);
    section.append(r);
    return r;
  };
  const input = (field, type, id = `settings-${field}`) => {
    const c = el("input", { type, "data-field": field, id });
    if (type === "checkbox") {
      c.classList.add("ui-switch");
      c.setAttribute("role", "switch");
    }
    return (controls[field] = c);
  };
  const checkbox = (field, id) => input(field, "checkbox", id);
  const line = (section, key, label, type, withSupport) => row(section, key, label, input(key, type), withSupport, `settings-${key}`);

  const os = ctx.os ?? localOs();
  const device = group("computer", "This computer");
  line(device, "name", "Device name", "text");
  const port = line(device, "port", "Connection port", "number");
  const portNote = el("p", { class: "settings-hint", "data-role": "port-note", id: "settings-port-note" },
    "After you change the port, other devices must reconnect using the new port.");
  portNote.hidden = true;
  port.append(portNote);
  controls.port.setAttribute("min", "1");
  controls.port.setAttribute("max", "65535");
  const incoming = line(device, "listening", "Accept incoming connections", "checkbox");
  const listener = el("p", { id: "settings-listener", class: "settings-hint", "data-role": "listener", role: "status" });
  controls.listening.setAttribute("aria-describedby", "settings-listener");
  const retry = el("button", { type: "button", "data-action": "retry-listener" }, "Retry listening");
  retry.hidden = true;
  incoming.append(listener, retry);
  const startup = line(device, "autostart", "Launch Tetituts at sign-in", "checkbox");
  startup.append(el("p", { class: "settings-hint", id: "settings-startup-note" },
    `Closing the window keeps Tetituts in the ${os === "macos" ? "menu bar" : "system tray"}.`));
  controls.autostart.setAttribute("aria-describedby", "settings-startup-note");

  const control = group("input", "Mouse and keyboard");
  line(control, "controller", "Control other devices", "checkbox", true);
  const pointer = line(control, "shared_pointer", "Share one pointer across devices", "checkbox");
  // Linux belum mengiklankan cap pointer bersama (engine mengabaikan setelannya di sana).
  const sharedOff = os === "linux";
  const pointerNote = el("p", { class: "settings-hint", "data-role": "shared-pointer-note", id: "settings-shared_pointer-note" },
    sharedOff ? "Not supported on Linux yet."
      : "Only one cursor stays visible. Any connected mouse or keyboard can control it. Turn this on for every device, pair every device with every other, and allow control in both directions.");
  if (sharedOff) pointer.append(pointerNote);
  else {
    const help = el("details", { class: "settings-learn" });
    help.append(el("summary", { "aria-label": "Learn more about sharing one pointer" }, "Learn more"), pointerNote);
    pointer.append(help);
  }
  controls.shared_pointer.setAttribute("aria-describedby", "settings-shared_pointer-note");
  const modLabels = modifierLabels(os);
  const shortcut = el("details", { class: "settings-shortcut" });
  const shortcutSummary = el("summary");
  const keycaps = el("span", { class: "settings-keycaps", "aria-hidden": "true" });
  shortcutSummary.append(keycaps, el("span", { class: "settings-edit-key" }, "Edit"));
  const chordBox = el("span", { class: "settings-chord", role: "group", "aria-label": "Shortcut to return to this computer" });
  for (const m of MODS) {
    const lab = el("label");
    const cb = (controls[`chord_${m}`] = el("input", { type: "checkbox", "data-field": `chord_${m}`, id: `settings-chord_${m}` }));
    lab.append(cb, el("span", {}, modLabels[m]));
    chordBox.append(lab);
  }
  controls.chord_key = el("select", { "data-field": "chord_key", id: "settings-chord_key", "aria-label": "Main key for the return shortcut" });
  for (const [value, label] of KEY_LABELS) controls.chord_key.append(el("option", { value }, label));
  chordBox.append(controls.chord_key);
  shortcut.append(shortcutSummary, chordBox);
  row(control, "chord", "Shortcut to return to this computer", shortcut);
  function showShortcut() {
    const keys = MODS.filter(m => controls["chord_" + m].checked).map(m => modLabels[m]);
    keys.push(KEY_LABELS.get(controls.chord_key.value) ?? "Choose a key");
    const label = "Edit return shortcut, " + keys.join(" + ");
    if (shortcutSummary.getAttribute("aria-label") === label) return;
    shortcutSummary.setAttribute("aria-label", label);
    keycaps.replaceChildren(...keys.map(key => el("kbd", {}, key)));
  }
  on(shortcut, "keydown", e => {
    if (e.key !== "Escape" || !shortcut.open) return;
    e.stopPropagation();
    shortcut.open = false;
    shortcutSummary.focus();
  });

  const files = group("folder", "Incoming files");
  const dirVal = el("output", { class: "settings-dir", "data-field": "receive_dir", id: "settings-receive_dir", tabindex: "0", dir: "ltr" });
  const pick = el("button", { type: "button", "data-action": "pick-dir" }, "Choose folder");
  const dirBox = el("span", { class: "settings-folder" });
  dirBox.append(dirVal, pick);
  row(files, "receive_dir", "Destination folder", dirBox, false, "settings-receive_dir");
  const accept = line(files, "auto_accept_files", "Accept files automatically", "checkbox", true);
  accept.append(el("p", { class: "settings-hint", id: "accept-risk", "data-role": "accept-warning" },
    "Paired devices with permission can save files here without asking first."));
  controls.auto_accept_files.setAttribute("aria-describedby", "accept-risk settings-support-auto_accept_files");

  const extras = el("div", { class: "settings-extras" });
  form.append(extras);
  const updates = group("update", "App updates", extras);
  updates.setAttribute("data-app-updates", "");
  updates.setAttribute("tabindex", "-1");
  updates.hidden = true;
  const appVersion = el("p", { class: "settings-hint", "data-role": "app-version" });
  const autoUpdate = el("input", { type: "checkbox", role: "switch", class: "ui-switch", id: "settings-auto-update", disabled: "", "aria-describedby": "settings-auto-update-help" });
  const autoUpdateRow = el("div", { class: "settings-row" });
  autoUpdateRow.append(el("label", { for: "settings-auto-update" }, "Install updates automatically on launch"), autoUpdate,
    el("p", { class: "settings-hint", id: "settings-auto-update-help" }, "This preference saves immediately."));
  autoUpdateRow.hidden = os === "macos";
  const updateButton = el("button", { type: "button", "data-action": "app-update" }, "Check for updates");
  const updateStatus = el("p", { class: "settings-update-status", "data-role": "app-update-status", role: "status" });
  const progress = el("progress", { max: "100", "aria-label": "Update download progress" });
  const percent = el("span", { "aria-hidden": "true" });
  const updateProgress = el("div", { class: "settings-update-progress" });
  updateProgress.hidden = true;
  updateProgress.append(progress, percent);
  updates.append(appVersion, autoUpdateRow, updateButton, updateStatus, updateProgress);

  const experiments = group("experiment", "Experimental features", extras);
  const restart = el("p", { class: "settings-hint", "data-role": "experimental_restart" }, "Save and restart the app to apply these changes.");
  const availableRows = el("div", { class: "settings-experimental" });
  const unavailable = el("details", { class: "settings-unavailable" });
  const unavailableSummary = el("summary");
  const unavailableRows = el("div");
  unavailable.append(unavailableSummary, unavailableRows);
  experiments.append(restart, availableRows, unavailable);
  const expRows = new Map();
  for (const [k, label] of EXPERIMENTAL) {
    const id = "settings-experimental-" + k;
    expRows.set(k, row(availableRows, k, label, checkbox("exp_" + k, id), true, id));
  }

  const formErr = el("div", { class: "settings-error", "data-error": "form", role: "alert" });
  const dirtyNote = el("span", { class: "settings-hint", "data-role": "dirty-note", id: "settings-dirty-note" }, "You have unsaved changes.");
  dirtyNote.hidden = true;
  const save = el("button", { type: "button", "data-action": "save", "aria-disabled": "true" }, "Save");
  const discard = el("button", { type: "button", "data-action": "discard", "data-tooltip": "Restore the last saved settings" }, "Discard changes");
  discard.hidden = true;
  const footer = el("div", { class: "settings-footer" });
  const saved = el("span", { role: "status", "data-role": "saved" });
  footer.append(formErr, saved, dirtyNote, discard, save);
  form.append(footer);
  root.replaceChildren(el("h2", {}, "Settings"), form);

  let dismissSuccess;
  function clearSuccess() {
    dismissSuccess?.();
    dismissSuccess = null;
    saved.textContent = "";
  }
  function success(message, detail = message) {
    clearSuccess();
    if (ctx.toast) dismissSuccess = ctx.toast(message);
    else {
      saved.textContent = detail;
      const timer = doc.defaultView?.setTimeout?.(clearSuccess, 3600);
      dismissSuccess = () => doc.defaultView?.clearTimeout?.(timer);
    }
  }

  // ---- model <-> kontrol ----
  let draftDir = ""; // path + label terpilih
  let draftDirLabel = "";
  // Nilai tersimpan satu kontrol, dalam bentuk yang sama dengan draftValue().
  function savedValue(field, src = latest) {
    const s = src ?? {};
    if (field === "receive_dir") return s.receive_dir ?? "";
    if (field === "name") return s.name ?? "";
    if (field === "port") return String(s.port ?? "");
    if (field === "chord_key") return s.chord?.key ?? "";
    if (field.startsWith("chord_")) return !!s.chord?.[field.slice(6)];
    if (field.startsWith("exp_")) return !!s.experimental?.[field.slice(4)];
    return !!s[field];
  }
  // Pertahankan nilai hasil Simpan per kontrol sampai snapshot mengonfirmasinya.
  // Engine tanpa revisi memakai snapshot pertama sesudah Simpan.
  const pinned = new Map();
  let latestRev = null; // settings_rev snapshot terakhir (null bila engine tidak mengirimnya)
  // Revisi yang harus dicapai snapshot agar `pinned` dilepas: revisi efektif dari balasan
  // settings_set (`>=`), atau bila engine tidak mengirimnya, revisi terakhir saat Simpan
  // dikirim (`>`).
  let pinnedRev = null;
  let pinnedExact = false;
  const baseValue = (f) => (pinned.has(f) ? pinned.get(f) : savedValue(f));
  /** Pengaturan tersimpan menurut panel: snapshot terakhir + nilai yang dikonfirmasi Simpan. */
  function effective() {
    const out = { ...latest, chord: { ...(latest?.chord ?? {}) }, experimental: { ...(latest?.experimental ?? {}) } };
    for (const [f, v] of pinned) {
      if (f === "port") out.port = Number(v);
      else if (f === "chord_key") out.chord.key = v;
      else if (f.startsWith("chord_")) out.chord[f.slice(6)] = v;
      else if (f.startsWith("exp_")) out.experimental[f.slice(4)] = v;
      else out[f] = v;
    }
    return out;
  }
  // Bentuk yang akan disimpan: teks dipangkas, port sebagai angka ("024832" sama dengan 24832).
  const norm = (field, v) => {
    if (typeof v !== "string" || field === "receive_dir") return v;
    const t = v.trim();
    return field === "port" && /^\d+$/.test(t) ? String(Number(t)) : t;
  };
  const same = (f) => norm(f, draftValue(f)) === norm(f, baseValue(f));
  const changed = (f) => !same(f) && !(f.startsWith("exp_") && controls[f].hasAttribute("disabled"));
  /** Ada suntingan yang nilainya berbeda dari yang tersimpan (bukan sekadar pernah disentuh).
   *  Sebelum pengaturan termuat, setiap suntingan dianggap perubahan yang tertunda. */
  const hasChanges = () => (latest ? [...touched].some(changed) : touched.size > 0);
  const canSave = (dirty = hasChanges()) => !!latest && dirty && !saving && !picking && !installing;
  const syncDirty = () => {
    const dirty = hasChanges();
    if (dirty) {
      save.setAttribute("data-dirty", "true");
      save.setAttribute("aria-describedby", "settings-dirty-note");
    } else {
      save.removeAttribute("data-dirty");
      save.removeAttribute("aria-describedby");
    }
    dirtyNote.hidden = !dirty;
    if (!dirty && doc.activeElement === discard) save.focus?.({ preventScroll: true });
    discard.hidden = !dirty;
    discard.disabled = !latest || saving || picking || installing;
    // Keep the footer's focus target when Discard disappears or a save completes.
    if (canSave(dirty)) save.removeAttribute("aria-disabled");
    else save.setAttribute("aria-disabled", "true");
    if (waitingForEdits) showUpdateBlock();
    const general = doc.querySelector('[data-view="settings"]');
    if (dirty) {
      general?.setAttribute("data-draft", "");
      general?.setAttribute("aria-label", "General, unsaved changes");
    } else {
      general?.removeAttribute("data-draft");
      general?.removeAttribute("aria-label");
    }
    showListener();
    const portChanged = touched.has("port") && !!latest && !same("port");
    portNote.hidden = !portChanged;
    if (portChanged) controls.port.setAttribute("aria-describedby", "settings-port-note");
    else controls.port.removeAttribute("aria-describedby");
  };
  function showListener() {
    if (!actual || !latest) return;
    const s = effective();
    const mismatch = s.listening && (!actual.listening || actual.port !== s.port);
    const endpoint = actual.listening ? `Listening on port ${actual.port}.` : "Not listening.";
    const status = mismatch ? `${endpoint} Saved port ${s.port} is unavailable. ${bindError}`.trim() : endpoint;
    if (listener.textContent !== status) listener.textContent = status;
    listener.setAttribute("data-state", mismatch ? "error" : actual.listening ? "listening" : "off");
    retry.hidden = !mismatch;
    retry.disabled = retrying || saving || hasChanges();
  }
  on(retry, "click", async () => {
    if (retry.hidden || retry.disabled || installing) return;
    retrying = true;
    showListener();
    try { await ctx.ipc.invoke("set_listening", { on: true }); }
    catch (e) { bindError = errText(e); }
    finally { retrying = false; if (alive) showListener(); }
  });
  const mine = (f) => !touched.has(f);
  /** Isi ulang kontrol yang belum disunting dari `latest`. */
  function fill() {
    if (!latest) return;
    const s = effective();
    if (mine("name")) controls.name.value = s.name ?? "";
    if (mine("port")) controls.port.value = String(s.port ?? "");
    if (mine("listening")) controls.listening.checked = !!s.listening;
    if (mine("controller")) controls.controller.checked = !!s.controller;
    if (mine("shared_pointer")) controls.shared_pointer.checked = !!s.shared_pointer;
    // Setelan yang sudah menyala (mis. berkas dari OS lain) tetap bisa dimatikan.
    const lock = installing || (sharedOff && !controls.shared_pointer.checked);
    controls.shared_pointer.disabled = lock;
    if (lock) controls.shared_pointer.setAttribute("disabled", "");
    else controls.shared_pointer.removeAttribute("disabled");
    if (mine("receive_dir")) { draftDir = s.receive_dir ?? ""; draftDirLabel = ""; showDir(); }
    for (const m of MODS) if (mine(`chord_${m}`)) controls[`chord_${m}`].checked = !!s.chord?.[m];
    if (mine("chord_key")) controls.chord_key.value = s.chord?.key ?? "";
    showShortcut();
    if (mine("auto_accept_files")) controls.auto_accept_files.checked = !!s.auto_accept_files;
    if (mine("autostart")) controls.autostart.checked = !!s.autostart;
    for (const [k] of EXPERIMENTAL) if (mine(`exp_${k}`)) controls[`exp_${k}`].checked = !!s.experimental?.[k];
  }
  function showDir() {
    const path = displayFolder(draftDir, os);
    const showLabel = draftDirLabel && draftDirLabel !== draftDir && !path.endsWith((os === "windows" ? "\\" : "/") + draftDirLabel);
    const text = showLabel ? `${draftDirLabel} (${path})` : path;
    if (dirVal.textContent !== text) dirVal.textContent = text;
    if (!draftDir) dirVal.removeAttribute("data-tooltip");
    else if (dirVal.getAttribute("data-tooltip") !== draftDir) dirVal.setAttribute("data-tooltip", draftDir);
  }

  function draftValue(field) {
    if (field === "receive_dir") return draftDir;
    const control = controls[field];
    return control.getAttribute("type") === "checkbox" ? control.checked : control.value;
  }

  /** Objek Settings LENGKAP: dasar `latest`, hanya bidang `touched` ditimpa dari kontrol. */
  function collect() {
    const out = effective();
    if (touched.has("name")) out.name = controls.name.value.trim();
    if (touched.has("port")) out.port = controls.port.value;
    for (const f of ["listening", "controller", "shared_pointer", "auto_accept_files", "autostart"]) if (touched.has(f)) out[f] = !!controls[f].checked;
    if (touched.has("receive_dir")) out.receive_dir = draftDir;
    for (const m of MODS) if (touched.has(`chord_${m}`)) out.chord[m] = !!controls[`chord_${m}`].checked;
    if (touched.has("chord_key")) out.chord.key = controls.chord_key.value.trim();
    for (const [k] of EXPERIMENTAL) if (touched.has(`exp_${k}`) && !controls[`exp_${k}`].hasAttribute("disabled")) out.experimental[k] = !!controls[`exp_${k}`].checked;
    return out;
  }

  let lastUnavailable;
  function showSupport() {
    const available = availableBackends(support, os);
    const labels = {
      controller: supportFor(support, { os, role: "controller", feature: "capture" }),
      auto_accept_files: supportFor(support, { os, feature: "file_transfer" }),
      drag_native: LABEL_NOT_DONE,
      ble: available.ble ? supportFor(support, { os, route: "ble" }) : LABEL_NOT_IN_BUILD,
      wayland: os !== "linux" ? "Only available on Linux" :
        available.wayland ? supportFor(support, { os: "linux_wayland", route: "lan" }) : LABEL_NOT_IN_BUILD,
    };
    for (const [k, node] of Object.entries(supports)) renderSupportLabel(node, labels[k]);
    if (installing) return;
    // sakelar tanpa efek di build ini dinonaktifkan. drag_native belum punya kode sama
    // sekali; ble hanya ada bila desktop dikompilasi dengan fitur `ble`.
    const inert = {
      drag_native: true,
      ble: !available.ble,
      wayland: !available.wayland,
    };
    const unavailableKeys = Object.keys(inert).filter(k => inert[k]);
    if (lastUnavailable !== unavailableKeys.join(",")) {
      lastUnavailable = unavailableKeys.join(",");
      const focus = doc.activeElement;
      const wasEditing = focus && availableRows.contains(focus);
      const active = [...expRows].filter(([k]) => !inert[k]).map(([, row]) => row);
      availableRows.replaceChildren(...active);
      unavailableRows.replaceChildren(...unavailableKeys.map(k => expRows.get(k)));
      availableRows.hidden = restart.hidden = !active.length;
      unavailable.hidden = !unavailableKeys.length;
      unavailableSummary.textContent = `Unavailable features (${unavailableKeys.length})`;
      if (wasEditing) (availableRows.contains(focus) ? focus : unavailableSummary).focus?.({ preventScroll: true });
    }
    for (const [k, off] of Object.entries(inert)) {
      const c = controls[`exp_${k}`];
      if (off) { c.setAttribute("disabled", ""); c.setAttribute("aria-disabled", "true"); }
      else { c.removeAttribute("disabled"); c.removeAttribute("aria-disabled"); }
    }
  }

  const invalid = { name: () => controls.name, port: () => controls.port, chord: () => controls.chord_key };
  for (const [key, field] of Object.entries(invalid)) field().setAttribute("aria-errormessage", errs[key].getAttribute("id"));
  const clearErrors = () => {
    for (const n of Object.values(errs)) n.textContent = "";
    for (const c of Object.values(invalid)) c()?.removeAttribute("aria-invalid");
    formErr.textContent = "";
  };

  // Nilai awal disimpan sejak suntingan pertama, termasuk saat snapshot baru
  // tiba sebelum Simpan. Seluruh chord harus divalidasi sebagai satu kesatuan.
  const originals = new Map();
  const patchKey = (f) => f.startsWith("chord_") ? "chord" : f;
  const patchValue = (key, src) => {
    if (key === "chord") return src.chord;
    if (key === "port") return src.port;
    return savedValue(key, src);
  };
  function markEdited(f) {
    clearSuccess();
    const key = patchKey(f);
    if (key === "chord") showShortcut();
    if (invalid[key] && errs[key].textContent) {
      errs[key].textContent = "";
      invalid[key]().removeAttribute("aria-invalid");
    }
    if (!saving && latest && draftValue(f) === baseValue(f)) {
      touched.delete(f);
      if (![...touched].some((other) => patchKey(other) === key)) originals.delete(key);
    } else {
      touched.add(f);
      if (latest && !originals.has(key)) originals.set(key, patchValue(key, effective()));
    }
    syncDirty();
  }

  function changes(draft) {
    const base = effective();
    const patch = {};
    for (const f of touched) {
      if (!changed(f)) continue;
      const key = patchKey(f);
      const before = originals.get(key) ?? patchValue(key, base);
      patch[key] = { before, after: patchValue(key, draft) };
    }
    return patch;
  }

  // ---- aksi ----
  on(discard, "click", () => {
    if (discard.hidden || discard.disabled) return;
    touched.clear();
    originals.clear();
    clearErrors();
    fill();
    syncDirty();
    success("Changes discarded.");
  });

  async function doSave() {
    if (!canSave()) return;
    clearSuccess();
    clearErrors();
    const base = latest; // R-1: update(state) selama invoke lebih baru dari s
    const sentFields = new Set(touched);
    const sendRev = latestRev;
    const s = collect();
    const v = validateSettings(s);
    if (!v.ok) {
      for (const [k, msg] of Object.entries(v.errors)) errs[k].textContent = msg;
      // Bawa pengguna ke kolom yang salah: di jendela kecil pesannya bisa berada di luar layar.
      const bad = Object.keys(invalid).filter((k) => v.errors[k]);
      for (const k of bad) invalid[k]()?.setAttribute("aria-invalid", "true");
      if (v.errors.chord) shortcut.open = true;
      invalid[bad[0]]?.()?.focus?.();
      errs[bad[0]]?.scrollIntoView?.({ block: "center" }); // keluar dari bawah bilah Save yang menempel
      return;
    }
    s.port = Number(String(s.port).trim());
    saving = true;
    syncDirty();
    save.setAttribute("aria-busy", "true");
    save.textContent = "Saving…";
    try {
      const res = await ctx.ipc.invoke("settings_set", { patch: changes(s) });
      if (!alive) return;
      const appliedRev = Number.isFinite(res?.settings_rev) ? res.settings_rev : null;
      const observed = appliedRev !== null && latestRev !== null && latestRev >= appliedRev;
      if (observed) {
        pinned.clear();
      } else if (res?.settings && appliedRev !== null) {
        // Revisi yang dikonfirmasi aktor sudah mencakup perubahan dari luar panel.
        latest = res.settings;
        latestRev = appliedRev;
        pinned.clear();
      } else {
        if (latest === base) latest = s;
        for (const f of sentFields) pinned.set(f, savedValue(f, s));
        pinnedRev = appliedRev ?? sendRev;
        pinnedExact = appliedRev !== null;
      }
      // Lepas suntingan yang sudah tersimpan dan pertahankan perubahan selama IPC.
      for (const field of touched) {
        const draft = draftValue(field);
        const submitted = sentFields.has(field) && norm(field, draft) === savedValue(field, s);
        if (draft === baseValue(field) || submitted) touched.delete(field);
      }
      // Bila pengguna meneruskan suntingannya saat IPC, perubahan berikutnya
      // harus dibandingkan dengan nilai yang barusan dikirim.
      for (const field of sentFields) {
        const key = patchKey(field);
        if ([...touched].some((f) => patchKey(f) === key)) originals.set(key, patchValue(key, s));
        else originals.delete(key);
      }
      syncDirty();
      fill();
      const pending = hasChanges() ? " You still have unsaved changes." : "";
      success("Settings saved." + pending, `Settings saved${appliedRev === null ? "" : ` (revision ${appliedRev})`}.${pending}`);
    } catch (e) {
      if (e?.code === "settings_conflict") originals.clear();
      if (alive) formErr.textContent = `Could not save settings. ${errText(e)}`;
    } finally {
      saving = false;
      save.removeAttribute("aria-busy");
      save.textContent = "Save";
      if (alive) syncDirty();
    }
  }

  async function doPick() {
    if (picking || installing) return;
    picking = true;
    syncDirty();
    pick.setAttribute("aria-disabled", "true");
    pick.setAttribute("aria-busy", "true");
    clearErrors();
    let r;
    try {
      r = await ctx.ipc.invoke("pick_receive_dir");
    } catch (e) {
      if (alive) formErr.textContent = `Could not choose a folder. ${errText(e)}`;
      return;
    } finally {
      picking = false;
      pick.removeAttribute("aria-disabled");
      pick.removeAttribute("aria-busy");
      if (alive) syncDirty();
    }
    if (!alive || !r || typeof r.path !== "string" || !r.path) return; // batal = tidak berubah
    draftDir = r.path;
    draftDirLabel = r.label ?? "";
    showDir();
    // Sama dengan kontrol lain: memilih kembali folder tersimpan bukan suntingan.
    markEdited("receive_dir");
  }

  let availableVersion = null;
  let checkingOrInstalling = false;
  let updateNotice = 0;
  let waitingForEdits = false;
  const versionReady = () => `Version ${availableVersion} is available. Tetituts will restart after installation.`;
  function showUpdateBlock() {
    waitingForEdits = picking || saving || hasChanges();
    const text = picking ? "Finish choosing a folder before installing the update."
      : saving ? "Wait for your settings to finish saving."
      : waitingForEdits ? "Save or discard your changes before installing the update."
      : versionReady();
    if (updateStatus.textContent !== text) updateStatus.textContent = text;
  }
  const announceUpdate = (message) => {
    if (root.hidden) {
      updateNotice = ctx.notify?.(message, {
        panel: "settings", label: "View update", update: true, ifIdle: true,
      });
    }
  };

  const stopProgress = ctx.ipc.listen?.(EVENTS.app_update_progress, (event) => {
    if (!alive || !installing) return;
    if (event?.phase === "installing") {
      updateStatus.textContent = `Installing version ${availableVersion}…`;
      updateProgress.hidden = true;
      return;
    }
    if (event?.phase !== "downloading") return;
    if (updateProgress.hidden) {
      updateStatus.textContent = `Downloading version ${availableVersion}…`;
      updateProgress.hidden = false;
    }
    const { downloaded, total } = event;
    if (Number.isFinite(total) && total > 0 && Number.isFinite(downloaded) && downloaded >= 0) {
      const value = Math.min(100, Math.floor(downloaded / total * 100));
      progress.setAttribute("value", String(value));
      percent.textContent = `${value}%`;
    }
  });
  if (stopProgress) cleanups.push(stopProgress);

  async function doUpdate(onLaunch = false) {
    if (checkingOrInstalling) return;
    checkingOrInstalling = true;
    let restarting = false;
    let locked = [];
    updateButton.setAttribute("aria-disabled", "true");
    updateButton.setAttribute("aria-busy", "true");
    try {
      if (!availableVersion) {
        updateStatus.textContent = "Checking for updates…";
        availableVersion = await ctx.ipc.invoke("app_update_check");
        if (!alive) return;
        updateStatus.textContent = availableVersion ? versionReady() : "Tetituts is up to date.";
        ctx.update_available?.(availableVersion);
        if (!availableVersion || !onLaunch || os === "macos" || !autoUpdate.checked) {
          if (availableVersion && onLaunch) announceUpdate(`Tetituts ${availableVersion} is available.`);
          return;
        }
      }
      if (picking || saving || hasChanges()) {
        showUpdateBlock();
        if (onLaunch) announceUpdate(`Tetituts ${availableVersion} is available.`);
        return;
      }
      installing = true;
      // Pembaruan bisa memulai ulang aplikasi begitu unduhan selesai.
      locked = [...Object.values(controls), pick, save].filter((node) => !node.hasAttribute("disabled"));
      for (const node of locked) node.setAttribute("disabled", "");
      ctx.dismiss_notice?.(updateNotice);
      updateStatus.textContent = "Checking whether Tetituts can restart…";
      progress.removeAttribute("value");
      percent.textContent = "";
      updateProgress.hidden = true;
      await ctx.ipc.invoke("app_update_install", { version: availableVersion });
      restarting = true;
      if (!alive) return;
      ctx.update_available?.(null);
      updateStatus.textContent = "Restarting Tetituts…";
    } catch (e) {
      if (!alive) return;
      if (e?.code === "versi_berubah") {
        availableVersion = null;
        ctx.update_available?.(null);
      }
      if (!onLaunch || autoUpdate.checked || installing) {
        const message = e?.code === "sesi_aktif"
          ? errText(e)
          : `${installing ? "Could not install the update." : "Could not check for updates."} ${errText(e)}`;
        updateStatus.textContent = message;
        if (onLaunch && installing) announceUpdate(message);
      } else {
        updateStatus.textContent = "";
      }
    } finally {
      updateProgress.hidden = true;
      updateButton.textContent = restarting
        ? "Restarting…"
        : availableVersion ? `Install version ${availableVersion}` : "Check for updates";
      if (!restarting) {
        checkingOrInstalling = false;
        installing = false;
        for (const node of locked) node.removeAttribute("disabled");
        if (locked.length) showSupport();
        updateButton.removeAttribute("aria-disabled");
        updateButton.removeAttribute("aria-busy");
      }
    }
  }

  for (const [f, c] of Object.entries(controls)) {
    // Suntingan yang kembali ke nilai tersimpan dilepas agar pembaruan dari luar tetap diikuti.
    // Selama penyimpanan berjalan bidang tetap ditandai (R-2: suntingan tidak boleh hilang).
    // Dilepas hanya bila teks mentahnya persis sama: nilai yang dipangkas (indikator dan
    // payload) tidak boleh membuat fill() menulis ulang kontrol saat pengguna masih mengetik
    // (mis. spasi di antara kata).
    const mark = () => markEdited(f);
    on(c, "input", mark);
    on(c, "change", mark);
  }
  const onEnter = (e) => {
    if (e.key !== "Enter" || e.isComposing || e.keyCode === 229 || e.repeat || !canSave()) return;
    e.preventDefault?.();
    void doSave();
  };
  on(controls.name, "keydown", onEnter);
  on(controls.port, "keydown", onEnter);
  on(save, "click", () => { void doSave(); });
  on(pick, "click", () => { void doPick(); });
  on(updateButton, "click", () => { void doUpdate(); });
  on(autoUpdate, "change", () => {
    try {
      doc.defaultView.localStorage.setItem(AUTO_UPDATE_KEY, String(autoUpdate.checked));
    } catch {
      autoUpdate.checked = !autoUpdate.checked;
      ctx.notify("Could not save the automatic update setting.");
    }
  });
  ctx.ipc.invoke("app_update_info").then(async (info) => {
    if (info.enabled) await stopProgress?.ready;
    if (!alive) return;
    updates.hidden = false;
    appVersion.textContent = `Version ${info.version}`;
    updateButton.hidden = !info.enabled;
    if (!info.enabled) {
      autoUpdateRow.hidden = true;
      const reason = info.reason || "Updates are unavailable in this build.";
      appVersion.textContent += ` · ${reason}`;
      return;
    }
    if (os === "macos") { void doUpdate(true); return; }
    try {
      autoUpdate.checked = doc.defaultView.localStorage.getItem(AUTO_UPDATE_KEY) === "true";
      autoUpdate.removeAttribute("disabled");
    } catch {
      updateStatus.textContent = "Could not load the automatic update setting.";
    }
    void doUpdate(true);
  }).catch(() => {});

  // ---- muat awal: settings_get, cadangan state.settings ----
  showSupport();
  (async () => {
    let s;
    try { s = await ctx.ipc.invoke("settings_get"); } catch (e) {
      s = ctx.state?.get?.()?.settings;
      if (!s && alive) formErr.textContent = `Could not load settings. ${errText(e)}`;
    }
    if (alive && s && !latest) { latest = s; fill(); syncDirty(); }
  })();

  return {
    listenFailed(message) { bindError = message; showListener(); },
    update(state) {
      support = state?.support;
      showSupport();
      // Pengaturan berubah dari luar panel: ikuti, kecuali kontrol yang sedang disunting.
      if (state?.settings) {
        const rev = Number.isFinite(state.settings_rev) ? state.settings_rev : null;
        if (latestRev !== null && (rev === null || rev < latestRev)) return;
        actual = state.me ?? actual;
        if (!state.settings.listening || (actual?.listening && actual.port === state.settings.port)) bindError = "";
        latest = state.settings;
        latestRev = rev;
        // Nilai hasil Simpan digantikan snapshot yang lebih baru dari Simpan itu.
        const reached = rev === null || pinnedRev === null || (pinnedExact ? rev >= pinnedRev : rev > pinnedRev);
        if (!saving && pinned.size && reached) pinned.clear();
        fill();
        syncDirty();
      }
    },
    unmount() {
      alive = false;
      clearSuccess();
      for (const fn of cleanups.splice(0)) fn();
      root.replaceChildren();
    },
  };
}
